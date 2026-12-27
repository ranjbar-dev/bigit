//! BGit search (SRCH-1, SRCH-2): two Tantivy indexes under one directory.
//!
//! * `entities`: projects, issues, merge requests and users.
//! * `code`: the files of every project's default branch.
//!
//! The indexes are a cache of Postgres and git: they can be deleted at any time and are
//! rebuilt from the database. A `VERSION` file records the schema; when it differs the
//! directories are wiped and the caller queues a full rebuild.
//!
//! Every document carries the access facts of its project (id, `internal`, ancestor
//! namespaces) so a query only returns documents the viewer may be allowed to see;
//! callers still re-check the returned page against Postgres, which is authoritative.
//! All calls block: run them on a blocking thread.
#![forbid(unsafe_code)]

pub mod files;
pub mod highlight;
pub mod query;
pub mod tokenize;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tantivy::collector::{Count, TopDocs};
use tantivy::directory::MmapDirectory;
use tantivy::query::{
    BooleanQuery, BoostQuery, EmptyQuery, Occur, PhraseQuery, Query as TQuery, TermQuery,
    TermSetQuery,
};
use tantivy::schema::{
    Field, INDEXED, IndexRecordOption, STORED, STRING, Schema, TextFieldIndexing, TextOptions,
    Value,
};
use tantivy::tokenizer::TextAnalyzer;
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term, doc};

pub use query::{Filter, FilterKind, Query, QueryError};

/// Bump whenever the schema or the tokenizer changes: the indexes are rebuilt.
pub const SCHEMA_VERSION: u32 = 1;
/// Memory of each index writer (bounded: one thread per index).
const WRITER_BYTES: usize = 32 * 1024 * 1024;
/// Results beyond this offset are not served (deep paging is an abuse vector).
pub const MAX_OFFSET: usize = 1000;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("search index: {0}")]
    Index(#[from] tantivy::TantivyError),
    #[error("search index directory: {0}")]
    Io(#[from] std::io::Error),
    #[error("search index directory: {0}")]
    Directory(#[from] tantivy::directory::error::OpenDirectoryError),
    #[error("search index writer lock poisoned")]
    Poisoned,
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Project,
    Issue,
    MergeRequest,
    User,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Project => "project",
            Kind::Issue => "issue",
            Kind::MergeRequest => "mr",
            Kind::User => "user",
        }
    }
}

/// Who may see a document's project.
#[derive(Clone, Debug, Default)]
pub struct Access {
    pub project_id: u64,
    /// Visible to every signed-in user.
    pub internal: bool,
    /// The project's namespace and every ancestor.
    pub namespaces: Vec<u64>,
}

#[derive(Clone, Debug)]
pub struct EntityDoc {
    pub kind: Kind,
    pub id: u64,
    /// `None` for users.
    pub access: Option<Access>,
    pub title: String,
    pub body: String,
    pub confidential: bool,
    pub author: u64,
    pub assignees: Vec<u64>,
    /// Open documents rank before closed ones of equal relevance.
    pub open: bool,
}

#[derive(Clone, Debug)]
pub struct CodeDoc {
    pub access: Access,
    pub path: String,
    pub blob: String,
    pub content: String,
}

/// The viewer's direct memberships (from `bigit_db::search::grants`).
#[derive(Clone, Debug, Default)]
pub struct Viewer {
    pub user_id: u64,
    /// Additional restriction, including for internal projects. An empty list matches nothing.
    pub allowed_projects: Option<Vec<u64>>,
    pub guest_namespaces: Vec<u64>,
    pub guest_projects: Vec<u64>,
    pub reporter_namespaces: Vec<u64>,
    pub reporter_projects: Vec<u64>,
}

/// Restricts a search to one project or one group (namespace) and below.
#[derive(Clone, Copy, Debug, Default)]
pub struct Scope {
    pub project_id: Option<u64>,
    pub namespace_id: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Page {
    pub offset: usize,
    pub limit: usize,
}

#[derive(Clone, Debug)]
pub struct CodeHit {
    pub project_id: u64,
    pub path: String,
    pub blob: String,
    pub lines: Vec<highlight::Line>,
}

#[derive(Clone, Debug)]
pub struct Hits<T> {
    pub items: Vec<T>,
    /// More results exist past this page (before the authorization re-check).
    pub more: bool,
}

#[derive(Clone, Copy)]
struct EntityFields {
    key: Field,
    kind: Field,
    id: Field,
    project: Field,
    ns: Field,
    internal: Field,
    confidential: Field,
    author: Field,
    assignee: Field,
    open: Field,
    title: Field,
    body: Field,
}

#[derive(Clone, Copy)]
struct CodeFields {
    key: Field,
    project: Field,
    ns: Field,
    internal: Field,
    path: Field,
    path_text: Field,
    file: Field,
    ext: Field,
    lang: Field,
    dirs: Field,
    blob: Field,
    content: Field,
}

fn text_options(stored: bool) -> TextOptions {
    let o = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer(tokenize::NAME)
            .set_index_option(IndexRecordOption::WithFreqsAndPositions),
    );
    if stored { o.set_stored() } else { o }
}

fn entity_schema() -> (Schema, EntityFields) {
    let mut b = Schema::builder();
    let f = EntityFields {
        key: b.add_text_field("key", STRING),
        kind: b.add_text_field("kind", STRING),
        id: b.add_u64_field("id", INDEXED | STORED),
        project: b.add_u64_field("project_id", INDEXED),
        ns: b.add_u64_field("ns", INDEXED),
        internal: b.add_u64_field("internal", INDEXED),
        confidential: b.add_u64_field("confidential", INDEXED),
        author: b.add_u64_field("author", INDEXED),
        assignee: b.add_u64_field("assignee", INDEXED),
        open: b.add_u64_field("open", INDEXED),
        title: b.add_text_field("title", text_options(false)),
        body: b.add_text_field("body", text_options(false)),
    };
    (b.build(), f)
}

fn code_schema() -> (Schema, CodeFields) {
    let mut b = Schema::builder();
    let f = CodeFields {
        key: b.add_text_field("key", STRING),
        project: b.add_u64_field("project_id", INDEXED | STORED),
        ns: b.add_u64_field("ns", INDEXED),
        internal: b.add_u64_field("internal", INDEXED),
        path: b.add_text_field("path", STRING | STORED),
        path_text: b.add_text_field("path_text", text_options(false)),
        file: b.add_text_field("file", STRING),
        ext: b.add_text_field("ext", STRING),
        lang: b.add_text_field("lang", STRING),
        dirs: b.add_text_field("dirs", STRING),
        blob: b.add_text_field("blob", STRING | STORED),
        content: b.add_text_field("content", text_options(true)),
    };
    (b.build(), f)
}

struct Store {
    reader: IndexReader,
    writer: Mutex<IndexWriter>,
}

impl Store {
    fn open(dir: &Path, schema: Schema) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let index = Index::open_or_create(MmapDirectory::open(dir)?, schema)?;
        index.tokenizers().register(
            tokenize::NAME,
            TextAnalyzer::from(tokenize::CodeTokenizer::default()),
        );
        let writer = index.writer_with_num_threads(1, WRITER_BYTES)?;
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()?;
        Ok(Self {
            reader,
            writer: Mutex::new(writer),
        })
    }

    fn writer(&self) -> Result<std::sync::MutexGuard<'_, IndexWriter>> {
        self.writer.lock().map_err(|_| Error::Poisoned)
    }

    fn commit(&self) -> Result<()> {
        self.writer()?.commit()?;
        self.reader.reload()?;
        Ok(())
    }

    fn docs(&self) -> u64 {
        self.reader.searcher().num_docs()
    }
}

/// Size of the index on disk and number of documents (for the admin page and benchmarks).
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub entity_docs: u64,
    pub code_docs: u64,
    pub bytes: u64,
}

pub struct Engine {
    root: PathBuf,
    entities: Store,
    ef: EntityFields,
    code: Store,
    cf: CodeFields,
}

fn u(field: Field, v: u64) -> Box<dyn TQuery> {
    Box::new(TermQuery::new(
        Term::from_field_u64(field, v),
        IndexRecordOption::Basic,
    ))
}

fn s(field: Field, v: &str) -> Box<dyn TQuery> {
    Box::new(TermQuery::new(
        Term::from_field_text(field, v),
        IndexRecordOption::Basic,
    ))
}

fn any_of(field: Field, values: &[u64]) -> Option<Box<dyn TQuery>> {
    (!values.is_empty()).then(|| {
        Box::new(TermSetQuery::new(
            values.iter().map(|v| Term::from_field_u64(field, *v)),
        )) as Box<dyn TQuery>
    })
}

fn or(clauses: Vec<Box<dyn TQuery>>) -> Box<dyn TQuery> {
    if clauses.is_empty() {
        return Box::new(EmptyQuery);
    }
    Box::new(BooleanQuery::new(
        clauses.into_iter().map(|q| (Occur::Should, q)).collect(),
    ))
}

/// One query term in `field`: a word, or a phrase of words.
fn term(field: Field, words: &[String]) -> Box<dyn TQuery> {
    if let [w] = words {
        Box::new(TermQuery::new(
            Term::from_field_text(field, w),
            IndexRecordOption::WithFreqs,
        ))
    } else {
        Box::new(PhraseQuery::new(
            words
                .iter()
                .map(|w| Term::from_field_text(field, w))
                .collect(),
        ))
    }
}

/// Every term must match in at least one of `fields` (with its boost).
fn text_query(q: &Query, fields: &[(Field, f32)]) -> Vec<(Occur, Box<dyn TQuery>)> {
    q.terms
        .iter()
        .map(|words| {
            let alternatives = fields
                .iter()
                .map(|&(f, boost)| {
                    Box::new(BoostQuery::new(term(f, words), boost)) as Box<dyn TQuery>
                })
                .collect();
            (Occur::Must, or(alternatives))
        })
        .collect()
}

fn version_file(root: &Path) -> PathBuf {
    root.join("VERSION")
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok()?.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

impl Engine {
    /// Opens (or creates) the indexes under `root`. The flag is `true` when they were
    /// (re)created empty and the caller must queue a full rebuild.
    pub fn open(root: &Path) -> Result<(Self, bool)> {
        std::fs::create_dir_all(root)?;
        let expected = SCHEMA_VERSION.to_string();
        let current = std::fs::read_to_string(version_file(root)).ok();
        let fresh = current.as_deref().map(str::trim) != Some(expected.as_str());
        if fresh {
            for d in ["entities", "code"] {
                let p = root.join(d);
                if p.exists() {
                    std::fs::remove_dir_all(&p)?;
                }
            }
        }
        let (es, ef) = entity_schema();
        let (cs, cf) = code_schema();
        let entities = Store::open(&root.join("entities"), es)?;
        let code = Store::open(&root.join("code"), cs)?;
        if fresh {
            let tmp = root.join("VERSION.tmp");
            std::fs::write(&tmp, &expected)?;
            std::fs::rename(&tmp, version_file(root))?;
        }
        Ok((
            Self {
                root: root.to_owned(),
                entities,
                ef,
                code,
                cf,
            },
            fresh,
        ))
    }

    fn entity_key(kind: Kind, id: u64) -> String {
        format!("{}:{id}", kind.as_str())
    }

    fn code_key(project: u64, path: &str) -> String {
        format!("{project}:{path}")
    }

    /// Adds or replaces a document (visible after [`Engine::commit`]).
    pub fn put_entity(&self, d: &EntityDoc) -> Result<()> {
        let f = self.ef;
        let key = Self::entity_key(d.kind, d.id);
        let w = self.entities.writer()?;
        w.delete_term(Term::from_field_text(f.key, &key));
        let mut doc = doc!(
            f.key => key,
            f.kind => d.kind.as_str(),
            f.id => d.id,
            f.confidential => u64::from(d.confidential),
            f.author => d.author,
            f.open => u64::from(d.open),
            f.title => d.title.as_str(),
            f.body => d.body.as_str(),
        );
        if let Some(a) = &d.access {
            doc.add_u64(f.project, a.project_id);
            doc.add_u64(f.internal, u64::from(a.internal));
            for n in &a.namespaces {
                doc.add_u64(f.ns, *n);
            }
        }
        for a in &d.assignees {
            doc.add_u64(f.assignee, *a);
        }
        w.add_document(doc)?;
        Ok(())
    }

    pub fn delete_entity(&self, kind: Kind, id: u64) -> Result<()> {
        self.entities.writer()?.delete_term(Term::from_field_text(
            self.ef.key,
            &Self::entity_key(kind, id),
        ));
        Ok(())
    }

    /// Removes a project's issues and merge requests (the project document too).
    pub fn delete_project_entities(&self, project: u64) -> Result<()> {
        self.entities
            .writer()?
            .delete_term(Term::from_field_u64(self.ef.project, project));
        Ok(())
    }

    pub fn put_code(&self, d: &CodeDoc) -> Result<()> {
        let f = self.cf;
        let key = Self::code_key(d.access.project_id, &d.path);
        let w = self.code.writer()?;
        w.delete_term(Term::from_field_text(f.key, &key));
        let mut doc = doc!(
            f.key => key,
            f.project => d.access.project_id,
            f.internal => u64::from(d.access.internal),
            f.path => d.path.as_str(),
            f.path_text => d.path.as_str(),
            f.file => files::file_name(&d.path),
            f.ext => files::extension(&d.path),
            f.blob => d.blob.as_str(),
            f.content => d.content.as_str(),
        );
        if let Some(l) = files::language(&d.path) {
            doc.add_text(f.lang, l.to_lowercase());
        }
        for n in &d.access.namespaces {
            doc.add_u64(f.ns, *n);
        }
        // `path:` matches a directory prefix or the file itself.
        for dir in files::directories(&d.path) {
            doc.add_text(f.dirs, dir);
        }
        doc.add_text(f.dirs, d.path.to_lowercase());
        w.add_document(doc)?;
        Ok(())
    }

    pub fn delete_code(&self, project: u64, path: &str) -> Result<()> {
        self.code.writer()?.delete_term(Term::from_field_text(
            self.cf.key,
            &Self::code_key(project, path),
        ));
        Ok(())
    }

    pub fn delete_project_code(&self, project: u64) -> Result<()> {
        self.code
            .writer()?
            .delete_term(Term::from_field_u64(self.cf.project, project));
        Ok(())
    }

    /// Makes every change since the last commit durable and searchable.
    pub fn commit(&self) -> Result<()> {
        self.entities.commit()?;
        self.code.commit()
    }

    /// Drops uncommitted changes (after a failed batch).
    pub fn rollback(&self) -> Result<()> {
        self.entities.writer()?.rollback()?;
        self.code.writer()?.rollback()?;
        Ok(())
    }

    /// Empties both indexes (committed by the next [`Engine::commit`]).
    pub fn clear(&self) -> Result<()> {
        self.entities.writer()?.delete_all_documents()?;
        self.code.writer()?.delete_all_documents()?;
        Ok(())
    }

    pub fn stats(&self) -> Stats {
        Stats {
            entity_docs: self.entities.docs(),
            code_docs: self.code.docs(),
            bytes: dir_size(&self.root.join("entities")) + dir_size(&self.root.join("code")),
        }
    }

    /// Who may see `kind` documents (projects need Guest, merge requests Reporter, issues
    /// Guest plus Reporter / author / assignee when confidential; users are public to
    /// signed-in users).
    fn entity_acl(&self, kind: Kind, v: &Viewer) -> Vec<(Occur, Box<dyn TQuery>)> {
        let f = self.ef;
        let readers = |namespaces: &[u64], projects: &[u64]| {
            let mut c = vec![u(f.internal, 1)];
            c.extend(any_of(f.ns, namespaces));
            c.extend(any_of(f.project, projects));
            or(c)
        };
        match kind {
            Kind::User => Vec::new(),
            Kind::Project => vec![(Occur::Must, readers(&v.guest_namespaces, &v.guest_projects))],
            Kind::MergeRequest => vec![(
                Occur::Must,
                readers(&v.reporter_namespaces, &v.reporter_projects),
            )],
            Kind::Issue => {
                let mut confidential = vec![
                    u(f.confidential, 0),
                    u(f.author, v.user_id),
                    u(f.assignee, v.user_id),
                ];
                confidential.extend(any_of(f.ns, &v.reporter_namespaces));
                confidential.extend(any_of(f.project, &v.reporter_projects));
                vec![
                    (Occur::Must, readers(&v.guest_namespaces, &v.guest_projects)),
                    (Occur::Must, or(confidential)),
                ]
            }
        }
    }

    /// Ids of matching `kind` documents the viewer may see, best first.
    pub fn search_entities(
        &self,
        kind: Kind,
        q: &Query,
        viewer: &Viewer,
        scope: Scope,
        page: &Page,
    ) -> Result<Hits<u64>> {
        let f = self.ef;
        let mut clauses = text_query(q, &[(f.title, 2.0), (f.body, 1.0)]);
        clauses.push((Occur::Must, s(f.kind, kind.as_str())));
        clauses.extend(self.entity_acl(kind, viewer));
        if kind != Kind::User {
            if let Some(ids) = &viewer.allowed_projects {
                clauses.push((
                    Occur::Must,
                    any_of(f.project, ids).unwrap_or_else(|| Box::new(EmptyQuery)),
                ));
            }
            if let Some(p) = scope.project_id {
                clauses.push((Occur::Must, u(f.project, p)));
            }
            if let Some(n) = scope.namespace_id {
                clauses.push((Occur::Must, u(f.ns, n)));
            }
        }
        // Open documents first among equals.
        clauses.push((Occur::Should, Box::new(BoostQuery::new(u(f.open, 1), 0.5))));
        let searcher = self.entities.reader.searcher();
        let Some((offset, limit)) = window(page) else {
            return Ok(Hits {
                items: Vec::new(),
                more: false,
            });
        };
        let top = searcher.search(
            &BooleanQuery::new(clauses),
            &TopDocs::with_limit(limit + 1)
                .and_offset(offset)
                .order_by_score(),
        )?;
        let more = top.len() > limit;
        let mut items = Vec::with_capacity(limit);
        for (_, addr) in top.into_iter().take(limit) {
            let d: TantivyDocument = searcher.doc(addr)?;
            if let Some(id) = d.get_first(f.id).and_then(|v| v.as_u64()) {
                items.push(id);
            }
        }
        Ok(Hits { items, more })
    }

    /// Matching files the viewer may read (Reporter, or internal projects).
    pub fn search_code(
        &self,
        q: &Query,
        viewer: &Viewer,
        scope: Scope,
        page: &Page,
    ) -> Result<Hits<CodeHit>> {
        let f = self.cf;
        let mut clauses = text_query(q, &[(f.content, 1.0), (f.path_text, 1.5)]);
        let mut readers = vec![u(f.internal, 1)];
        readers.extend(any_of(f.ns, &viewer.reporter_namespaces));
        readers.extend(any_of(f.project, &viewer.reporter_projects));
        clauses.push((Occur::Must, or(readers)));
        if let Some(ids) = &viewer.allowed_projects {
            clauses.push((
                Occur::Must,
                any_of(f.project, ids).unwrap_or_else(|| Box::new(EmptyQuery)),
            ));
        }
        if let Some(p) = scope.project_id {
            clauses.push((Occur::Must, u(f.project, p)));
        }
        if let Some(n) = scope.namespace_id {
            clauses.push((Occur::Must, u(f.ns, n)));
        }
        let mut positive: Vec<(FilterKind, Vec<Box<dyn TQuery>>)> = Vec::new();
        for filter in &q.filters {
            let clause = match filter.kind {
                FilterKind::FileName => s(f.file, &filter.value),
                FilterKind::Extension => s(f.ext, &filter.value),
                FilterKind::Language => s(f.lang, &filter.value),
                FilterKind::Path => s(f.dirs, &filter.value),
            };
            if filter.negated {
                clauses.push((Occur::MustNot, clause));
            } else if let Some((_, list)) = positive.iter_mut().find(|(k, _)| *k == filter.kind) {
                list.push(clause);
            } else {
                positive.push((filter.kind.clone(), vec![clause]));
            }
        }
        // Filters of one kind are alternatives; different kinds all apply.
        for (_, list) in positive {
            clauses.push((Occur::Must, or(list)));
        }
        let searcher = self.code.reader.searcher();
        let Some((offset, limit)) = window(page) else {
            return Ok(Hits {
                items: Vec::new(),
                more: false,
            });
        };
        let top = searcher.search(
            &BooleanQuery::new(clauses),
            &TopDocs::with_limit(limit + 1)
                .and_offset(offset)
                .order_by_score(),
        )?;
        let more = top.len() > limit;
        let mut items = Vec::with_capacity(limit);
        for (_, addr) in top.into_iter().take(limit) {
            let d: TantivyDocument = searcher.doc(addr)?;
            let text = |field| {
                d.get_first(field)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_owned()
            };
            let Some(project_id) = d.get_first(f.project).and_then(|v| v.as_u64()) else {
                continue;
            };
            let content = text(f.content);
            items.push(CodeHit {
                project_id,
                path: text(f.path),
                blob: text(f.blob),
                lines: highlight::snippet(&content, q.words()),
            });
        }
        Ok(Hits { items, more })
    }

    /// The number of indexed files of a project (tests and the admin page).
    pub fn code_files(&self, project: u64) -> Result<usize> {
        Ok(self
            .code
            .reader
            .searcher()
            .search(&*u(self.cf.project, project), &Count)?)
    }
}

/// `(offset, limit)` of a page, or `None` past [`MAX_OFFSET`].
fn window(page: &Page) -> Option<(usize, usize)> {
    let limit = page.limit.clamp(1, 100);
    (page.offset + limit <= MAX_OFFSET).then_some((page.offset, limit))
}

#[cfg(test)]
mod tests;
