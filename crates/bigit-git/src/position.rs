//! Moves diff discussion positions from an older merge request version to a
//! newer one, or reports them outdated. This ports the idea of GitLab CE's
//! `Gitlab::Diff::PositionTracer::LineStrategy`.
//!
//! Notation: the old version shows the diff `A..B` (merge base A, head B), the
//! new one `C..D`. Three tree diffs (`A..C`, `B..D`, `C..D`) map paths with
//! rename detection, and line diffs of the affected blobs map line numbers.
//!
//! - An added line (only `new_line`, in B) is followed into D. If it is gone,
//!   the position is outdated. If it is still added in `C..D` it stays an
//!   added line; if it now also exists in C it became an unchanged line and
//!   stays current only while `C..D` still shows it as context.
//! - A removed line (only `old_line`, in A) is followed into C, then into D
//!   the same way.
//! - An unchanged line (both numbers) is followed `A -> C` and `B -> D`. If it
//!   is in both it stays current while `C..D` shows it; if it is only in D it
//!   became an added line; otherwise it is outdated.
//!
//! "Shows" means the line is inside a hunk with three lines of context, the
//! same rule the diff API uses. An outdated discussion keeps its original
//! position and diff refs; the caller marks it outdated.
use crate::{
    diff::{self, Change, FileStat, FileStatus, LineKind},
    error::{Error, Result},
    exec,
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

/// The diff a position was made on: `base_sha` is the version's merge base
/// (`mr_versions.base_sha`), `head_sha` its source head.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiffRefs {
    pub base_sha: String,
    pub head_sha: String,
}

/// A line position inside a diff, as stored in `notes.position`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LinePosition {
    pub old_path: String,
    pub new_path: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Traced {
    /// The position on the new diff refs.
    Current(LinePosition),
    /// The line is no longer part of the diff.
    Outdated,
}

const MAX_PAIR_FILES: usize = 100_000;
/// Blobs above this size cannot be traced; [`Tracer::trace`] fails with
/// [`Error::Limit`] and the caller should mark the discussion outdated.
pub const MAX_TRACE_BLOB: u64 = 5 * 1024 * 1024;
const CONTEXT: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Pair {
    Ac,
    Bd,
    Cd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Side {
    Old,
    New,
}

struct PairMap {
    files: Vec<FileStat>,
    by_old: HashMap<String, usize>,
    by_new: HashMap<String, usize>,
}

#[derive(Clone)]
enum Mapper {
    Identity,
    Gone,
    Changes(std::sync::Arc<Vec<Change>>),
}

impl Mapper {
    fn old_to_new(&self, line: u32) -> Option<u32> {
        self.map(line, |c| (&c.before, &c.after))
    }
    fn new_to_old(&self, line: u32) -> Option<u32> {
        self.map(line, |c| (&c.after, &c.before))
    }
    fn map(
        &self,
        line: u32,
        sides: impl Fn(&Change) -> (&std::ops::Range<u32>, &std::ops::Range<u32>),
    ) -> Option<u32> {
        let changes = match self {
            Self::Identity => return Some(line),
            Self::Gone => return None,
            Self::Changes(changes) => changes,
        };
        let index = line.checked_sub(1)?;
        let mut offset = 0i64;
        for change in changes.iter() {
            let (from, to) = sides(change);
            if index < from.start {
                break;
            }
            if index < from.end {
                return None;
            }
            offset = i64::from(to.end) - i64::from(from.end);
        }
        u32::try_from(i64::from(index) + offset + 1).ok()
    }
}

/// Traces many positions between one pair of versions. Each tree diff and
/// each blob diff is computed at most once per tracer. Blocking: run it in
/// `spawn_blocking`.
pub struct Tracer<'a> {
    root: &'a Path,
    repo: gix::Repository,
    old: DiffRefs,
    new: DiffRefs,
    pairs: HashMap<Pair, PairMap>,
    mappers: HashMap<(Pair, Side, String), (String, Mapper)>,
    visible: HashMap<String, HashSet<(u32, u32)>>,
}

impl<'a> Tracer<'a> {
    pub fn new(root: &'a Path, old: DiffRefs, new: DiffRefs) -> Result<Self> {
        for id in [&old.base_sha, &old.head_sha, &new.base_sha, &new.head_sha] {
            exec::oid(id)?;
        }
        Ok(Self {
            root,
            repo: gix::open(root).map_err(|_| Error::Storage)?,
            old,
            new,
            pairs: HashMap::new(),
            mappers: HashMap::new(),
            visible: HashMap::new(),
        })
    }

    fn ends(&self, pair: Pair) -> (&str, &str) {
        match pair {
            Pair::Ac => (&self.old.base_sha, &self.new.base_sha),
            Pair::Bd => (&self.old.head_sha, &self.new.head_sha),
            Pair::Cd => (&self.new.base_sha, &self.new.head_sha),
        }
    }

    fn pair(&mut self, pair: Pair) -> Result<&PairMap> {
        if !self.pairs.contains_key(&pair) {
            let (from, to) = self.ends(pair);
            let (files, total) = diff::scan(self.root, from, to, &[], false, MAX_PAIR_FILES)?;
            if total > files.len() {
                return Err(Error::Limit);
            }
            let mut by_old = HashMap::new();
            let mut by_new = HashMap::new();
            for (i, f) in files.iter().enumerate() {
                if f.status != FileStatus::Added {
                    by_old.insert(f.old_path.clone(), i);
                }
                if f.status != FileStatus::Deleted {
                    by_new.insert(f.new_path.clone(), i);
                }
            }
            self.pairs.insert(
                pair,
                PairMap {
                    files,
                    by_old,
                    by_new,
                },
            );
        }
        self.pairs.get(&pair).ok_or(Error::Storage)
    }

    fn blobs(&self, file: &FileStat) -> Result<(Vec<u8>, Vec<u8>)> {
        match (
            diff::blob(&self.repo, &file.old_id, MAX_TRACE_BLOB)?,
            diff::blob(&self.repo, &file.new_id, MAX_TRACE_BLOB)?,
        ) {
            (Some(old), Some(new)) => Ok((old, new)),
            _ => Err(Error::Limit),
        }
    }

    /// Path on the other side of `pair` and the line mapper for it.
    fn lookup(&mut self, pair: Pair, side: Side, path: &str) -> Result<(String, Mapper)> {
        let key = (pair, side, path.to_owned());
        if let Some(found) = self.mappers.get(&key) {
            return Ok(found.clone());
        }
        let map = self.pair(pair)?;
        let index = match side {
            Side::Old => map.by_old.get(path),
            Side::New => map.by_new.get(path),
        };
        let found = match index.map(|&i| map.files[i].clone()) {
            None => (path.to_owned(), Mapper::Identity),
            Some(file) => {
                let other = match side {
                    Side::Old => file.new_path.clone(),
                    Side::New => file.old_path.clone(),
                };
                let gone = match side {
                    Side::Old => file.status == FileStatus::Deleted,
                    Side::New => file.status == FileStatus::Added,
                };
                let mapper = if gone || file.submodule() {
                    Mapper::Gone
                } else if file.old_id == file.new_id {
                    Mapper::Identity
                } else {
                    let (old, new) = self.blobs(&file)?;
                    Mapper::Changes(std::sync::Arc::new(diff::changes(&old, &new)))
                };
                (other, mapper)
            }
        };
        self.mappers.insert(key, found.clone());
        Ok(found)
    }

    /// Whether `C..D` shows the unchanged line `(c_line, d_line)` of `d_path`.
    fn shows(&mut self, d_path: &str, c_line: u32, d_line: u32) -> Result<bool> {
        if let Some(set) = self.visible.get(d_path) {
            return Ok(set.contains(&(c_line, d_line)));
        }
        let map = self.pair(Pair::Cd)?;
        let file = map.by_new.get(d_path).map(|&i| map.files[i].clone());
        let mut set = HashSet::new();
        if let Some(file) = file.filter(|f| f.old_id != f.new_id && !f.submodule()) {
            let (old, new) = self.blobs(&file)?;
            let changes = diff::changes(&old, &new);
            let hunks = diff::render(
                &diff::split_lines(&old),
                &diff::split_lines(&new),
                &changes,
                CONTEXT,
                "",
            );
            set.extend(
                hunks
                    .iter()
                    .flat_map(|h| &h.lines)
                    .filter(|l| l.kind == LineKind::Context)
                    .filter_map(|l| Some((l.old_line?, l.new_line?))),
            );
        }
        let shown = set.contains(&(c_line, d_line));
        self.visible.insert(d_path.to_owned(), set);
        Ok(shown)
    }

    fn current(old_path: String, new_path: String, old: Option<u32>, new: Option<u32>) -> Traced {
        Traced::Current(LinePosition {
            old_path,
            new_path,
            old_line: old,
            new_line: new,
        })
    }

    fn settle(&mut self, c_path: String, d_path: String, c: u32, d: u32) -> Result<Traced> {
        Ok(if self.shows(&d_path, c, d)? {
            Self::current(c_path, d_path, Some(c), Some(d))
        } else {
            Traced::Outdated
        })
    }

    pub fn trace(&mut self, position: &LinePosition) -> Result<Traced> {
        let lines_valid = [position.old_line, position.new_line]
            .iter()
            .all(|l| l.is_none_or(|n| n >= 1));
        if !exec::path_valid(&position.old_path)
            || !exec::path_valid(&position.new_path)
            || !lines_valid
            || (position.old_line.is_none() && position.new_line.is_none())
        {
            return Err(Error::Invalid);
        }
        if self.old == self.new {
            return Ok(Traced::Current(position.clone()));
        }
        match (position.old_line, position.new_line) {
            (None, Some(b_line)) => {
                let (d_path, bd) = self.lookup(Pair::Bd, Side::Old, &position.new_path)?;
                let Some(d_line) = bd.old_to_new(b_line) else {
                    return Ok(Traced::Outdated);
                };
                let (c_path, cd) = self.lookup(Pair::Cd, Side::New, &d_path)?;
                match cd.new_to_old(d_line) {
                    None => Ok(Self::current(c_path, d_path, None, Some(d_line))),
                    Some(c_line) => self.settle(c_path, d_path, c_line, d_line),
                }
            }
            (Some(a_line), None) => {
                let (c_path, ac) = self.lookup(Pair::Ac, Side::Old, &position.old_path)?;
                let Some(c_line) = ac.old_to_new(a_line) else {
                    return Ok(Traced::Outdated);
                };
                let (d_path, cd) = self.lookup(Pair::Cd, Side::Old, &c_path)?;
                match cd.old_to_new(c_line) {
                    None => Ok(Self::current(c_path, d_path, Some(c_line), None)),
                    Some(d_line) => self.settle(c_path, d_path, c_line, d_line),
                }
            }
            (Some(a_line), Some(b_line)) => {
                let (c_path, ac) = self.lookup(Pair::Ac, Side::Old, &position.old_path)?;
                let (d_path, bd) = self.lookup(Pair::Bd, Side::Old, &position.new_path)?;
                match (ac.old_to_new(a_line), bd.old_to_new(b_line)) {
                    (Some(c_line), Some(d_line)) => self.settle(c_path, d_path, c_line, d_line),
                    (None, Some(d_line)) => {
                        let (c_path, cd) = self.lookup(Pair::Cd, Side::New, &d_path)?;
                        Ok(if cd.new_to_old(d_line).is_none() {
                            Self::current(c_path, d_path, None, Some(d_line))
                        } else {
                            Traced::Outdated
                        })
                    }
                    _ => Ok(Traced::Outdated),
                }
            }
            (None, None) => Err(Error::Invalid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapper_shifts_and_drops_lines() {
        let changes = diff::changes(b"a\nb\nc\nd\n", b"x\na\nc\nd\ny\n");
        let m = Mapper::Changes(std::sync::Arc::new(changes));
        assert_eq!(m.old_to_new(1), Some(2));
        assert_eq!(m.old_to_new(2), None);
        assert_eq!(m.old_to_new(3), Some(3));
        assert_eq!(m.old_to_new(4), Some(4));
        assert_eq!(m.new_to_old(1), None);
        assert_eq!(m.new_to_old(5), None);
        assert_eq!(m.new_to_old(4), Some(4));
        assert_eq!(Mapper::Identity.old_to_new(7), Some(7));
        assert_eq!(Mapper::Gone.old_to_new(7), None);
    }
}
