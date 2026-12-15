use super::*;
use api::{BlameRange, Comparison, FileDiff};
use std::collections::HashMap;
use std::path::Path as FsPath;

#[derive(Deserialize)]
pub(super) struct Range {
    from: String,
    to: String,
    /// GitLab's `straight`: `false` (default) diffs `merge_base(from, to)..to`,
    /// `true` diffs `from..to` directly.
    #[serde(default)]
    straight: bool,
}

pub(super) async fn compare(
    auth: Authorized,
    Path(id): Path<String>,
    Query(range): Query<Range>,
) -> Result<Json<Comparison>> {
    let p = auth.repository(&id, 20).await?;
    let Json(mut comparison) = storage::run(move || {
        let root = storage::root(p.id)?;
        let reader = Reader::open(&root).map_err(error)?;
        let from = reader.resolve(&range.from).map_err(error)?;
        let to = reader.resolve(&range.to).map_err(error)?;
        let mut commits = reader
            .commits(&format!("{from}..{to}"), None, 0, 101, None, None)
            .map_err(error)?;
        let mut truncated = commits.len() > 100;
        commits.truncate(100);
        let (from, to) = (from.to_string(), to.to_string());
        // Without a common ancestor there is no merge base: fall back to the straight
        // diff and report `merge_base_sha: null`.
        let merge_base = if range.straight {
            None
        } else {
            bigit_git::compare::merge_base(&root, &from, &to).map_err(|e| match e {
                bigit_git::Error::NotFound => MISSING,
                bigit_git::Error::Invalid => BAD,
                _ => ERROR,
            })?
        };
        let diffs = patch(&root, merge_base.as_deref().unwrap_or(&from), &to)?;
        truncated |= diffs.iter().any(|d| d.truncated);
        Ok(Json(Comparison {
            commits: commits.into_iter().map(commit_info).collect(),
            diffs,
            truncated,
            merge_base_sha: merge_base,
        }))
    })
    .await?;
    crate::commit_users::attach(
        &auth.pool,
        auth.viewer,
        &mut comparison.commits.iter_mut().collect::<Vec<_>>(),
    )
    .await
    .map_err(|_| ERROR)?;
    Ok(Json(comparison))
}
pub(super) async fn diff(
    auth: Authorized,
    Path((id, sha)): Path<(String, String)>,
) -> Result<Json<Vec<FileDiff>>> {
    let p = auth.repository(&id, 20).await?;
    storage::run(move || {
        let root = storage::root(p.id)?;
        let reader = Reader::open(&root).map_err(error)?;
        let id = reader.resolve(&sha).map_err(error)?;
        let row = reader.commit(id).map_err(error)?;
        Ok(Json(patch(
            &root,
            row.parent_ids
                .first()
                .map(String::as_str)
                .unwrap_or("4b825dc642cb6eb9a060e54bf8d69288fbee4904"),
            &row.id,
        )?))
    })
    .await
}

// Use NUL-terminated paths instead of parsing quoted patch headers.
fn patch(root: &FsPath, from: &str, to: &str) -> Result<Vec<FileDiff>> {
    let names = read::bounded(
        repo::command(root).args([
            "diff",
            "--name-status",
            "--no-ext-diff",
            "--no-textconv",
            "-M",
            "-l200",
            "-z",
            from,
            to,
            "--",
        ]),
        1024 * 1024,
    )
    .map_err(error)?;
    let mut parts = names.split(|c| *c == 0);
    let mut diffs: Vec<FileDiff> = Vec::new();
    let mut remaining = 2 * 1024 * 1024usize;
    while let Some(status) = parts.next().filter(|v| !v.is_empty()) {
        if diffs.len() >= 100 || remaining == 0 {
            if let Some(d) = diffs.last_mut() {
                d.truncated = true
            }
            break;
        }
        let old_path = std::str::from_utf8(parts.next().ok_or(ERROR)?).map_err(|_| BAD)?;
        let renamed = status[0] == b'R';
        let new_path = if renamed {
            std::str::from_utf8(parts.next().ok_or(ERROR)?).map_err(|_| BAD)?
        } else {
            old_path
        };
        if !read::path_valid(old_path) || !read::path_valid(new_path) {
            return Err(BAD);
        }
        let mut cmd = repo::command(root);
        cmd.args([
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "-M",
            "-l200",
            from,
            to,
            "--",
            old_path,
        ]);
        if renamed {
            cmd.arg(new_path);
        }
        let (diff, truncated) = match read::bounded(&mut cmd, remaining.min(256 * 1024)) {
            Ok(bytes) => {
                remaining -= bytes.len();
                (String::from_utf8_lossy(&bytes).into_owned(), false)
            }
            Err(read::Error::Limit) => (String::new(), true),
            Err(e) => return Err(error(e)),
        };
        let binary = diff.lines().any(|l| l.starts_with("Binary files "));
        diffs.push(FileDiff {
            old_path: old_path.into(),
            new_path: new_path.into(),
            diff,
            binary,
            truncated,
            new_file: status[0] == b'A',
            deleted_file: status[0] == b'D',
            renamed_file: renamed,
        });
    }
    Ok(diffs)
}

pub(super) async fn blame(
    auth: Authorized,
    Path((id, path)): Path<(String, String)>,
    Query(opt): Query<Options>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = auth.repository(&id, 20).await?;
    let page = opt.page()?;
    let rows = storage::run(move || {
        let root = storage::root(p.id)?;
        let reader = Reader::open(&root).map_err(error)?;
        let target = reader
            .resolve(opt.reference.as_deref().unwrap_or(&p.default_branch))
            .map_err(error)?;
        let file = reader.file(target, &path, 1024 * 1024).map_err(error)?;
        let content = file.content.ok_or(LARGE)?;
        if content.contains(&0) {
            return Err(BAD);
        }
        if content.is_empty() {
            return Ok(vec![]);
        }
        let data = read::bounded(
            repo::command(&root).args(["blame", "--porcelain", &target.to_string(), "--", &path]),
            16 * 1024 * 1024,
        )
        .map_err(error)?;
        let mut rows = Vec::<BlameRange>::new();
        let mut commits = HashMap::new();
        let mut current = None;
        let mut start = 0;
        let mut skipped = 0;
        let mut last = None;
        for line in data.split(|c| *c == b'\n') {
            if let Some(text) = line.strip_prefix(b"\t") {
                let id = current.take().ok_or(ERROR)?;
                if last != Some(id) {
                    last = Some(id);
                    if skipped < page.offset {
                        skipped += 1;
                        continue;
                    }
                    if rows.len() > page.count {
                        break;
                    }
                    if let std::collections::hash_map::Entry::Vacant(entry) = commits.entry(id) {
                        entry.insert(commit_info(reader.commit(id).map_err(error)?));
                    }
                    rows.push(BlameRange {
                        start,
                        commit: commits.get(&id).ok_or(ERROR)?.clone(),
                        lines: vec![],
                    });
                }
                if let Some(row) = rows.last_mut() {
                    row.lines.push(String::from_utf8_lossy(text).into_owned());
                }
            } else if current.is_none() && !line.is_empty() {
                let header = std::str::from_utf8(line).map_err(|_| ERROR)?;
                let mut fields = header.split_ascii_whitespace();
                current = Some(read::oid(fields.next().ok_or(ERROR)?).map_err(error)?);
                start = fields
                    .nth(1)
                    .ok_or(ERROR)?
                    .parse::<u32>()
                    .map_err(|_| ERROR)?;
            }
        }
        Ok(rows)
    })
    .await?;
    let mut rows: Vec<BlameRange> = rows;
    rows.truncate(page.count + 1);
    crate::commit_users::attach(
        &auth.pool,
        auth.viewer,
        &mut rows.iter_mut().map(|r| &mut r.commit).collect::<Vec<_>>(),
    )
    .await
    .map_err(|_| ERROR)?;
    page.respond(rows, uri)
}
