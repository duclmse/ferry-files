use regex::Regex;

use crate::store::{Condition, DupeKind, FileRecord, Sort};

// ---------------------------------------------------------------------------
// Public result type
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct QueryResult {
    pub hits: Vec<FileRecord>,
    pub total: usize,
    pub took_ms: u64,
    pub mode_used: EvalStrategy,
    /// A limit ended the search with matches possibly left unread: only
    /// `content:`'s is told.
    pub capped: bool,
}

// ---------------------------------------------------------------------------
// QueryPlan
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct QueryPlan {
    pub sql_conditions: Vec<Condition>,
    pub tantivy_query: Option<String>,
    pub post_filters: Vec<PostFilter>,
    pub limit: Option<usize>,
    pub sort: Option<Sort>,
    pub offset: usize,
    pub strategy: EvalStrategy,
}

impl Default for QueryPlan {
    /// Every entry, read by the store alone.
    fn default() -> Self {
        QueryPlan {
            sql_conditions: Vec::new(),
            tantivy_query: None,
            post_filters: Vec::new(),
            limit: None,
            sort: None,
            offset: 0,
            strategy: EvalStrategy::IndexOnly,
        }
    }
}

#[derive(Debug, Clone)]
pub enum EvalStrategy {
    IndexOnly,
    ContentThenIndex,
    DupeSearch(DupeKind),
    FuzzyFilter(String),
}

#[derive(Debug)]
pub enum PostFilter {
    Regex {
        re: Regex,
        on_path: bool,
    },
    Child(String),
    WholeWord(String, bool),
    /// Rechecks of text that SQL matched as a superset: SQL either ignored
    /// case under `case:`, or widened non-ASCII letters it cannot fold.
    StartWith {
        text: String,
        case_sensitive: bool,
    },
    EndWith {
        text: String,
        case_sensitive: bool,
    },
    Literal {
        text: String,
        whole: bool,
        /// The text begins the path (`path:/usr`), rather than appearing in it.
        from_start: bool,
        on_path: bool,
        case_sensitive: bool,
    },
    /// `archiveof:` with wildcards, matched against the outer archive's path.
    ArchiveGlob {
        pattern: String,
        case_sensitive: bool,
    },
    /// `*`/`?` match over the whole name or path.
    Glob {
        pattern: String,
        on_path: bool,
        case_sensitive: bool,
    },
    ArchiveExclude,
    /// OR over branches that need post-fetch checks; SQL only narrows to a superset.
    Any(Vec<Branch>),
    /// NOT of a branch that needs post-fetch checks.
    Not(Branch),
}

/// One side of an OR / the inside of a NOT: matches when all of its SQL
/// conditions and all of its post-filters match.
#[derive(Debug)]
pub struct Branch {
    pub sql: Vec<Condition>,
    pub post: Vec<PostFilter>,
}
