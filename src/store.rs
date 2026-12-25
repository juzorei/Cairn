// Copyright (C) 2026 juzorei.
// SPDX-License-Identifier: AGPL-3.0-only

//! SQLite-backed storage with FTS5/BM25 search and a deterministic LIKE fallback.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::path::Path;
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use rusqlite::types::{Type, Value};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use thiserror::Error;

use crate::model::{
    Memory, MemoryKind, ModelError, NewMemory, SearchHit, MAX_IMPORTANCE, MIN_IMPORTANCE,
};

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS memories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    content TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'note',
    tags TEXT NOT NULL DEFAULT '[]',
    importance INTEGER NOT NULL DEFAULT 3,
    session_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_memories_kind ON memories(kind);
CREATE INDEX IF NOT EXISTS idx_memories_created_at ON memories(created_at);
"#;

// Standalone FTS5 table kept in sync by triggers. Rows are indexed regardless of
// `deleted_at`; every search query joins `memories` and filters active rows only.
const FTS_SCHEMA_SQL: &str = r#"
CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
    content,
    tags,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER IF NOT EXISTS memories_ai AFTER INSERT ON memories BEGIN
    INSERT INTO memories_fts(rowid, content, tags) VALUES (new.id, new.content, new.tags);
END;

CREATE TRIGGER IF NOT EXISTS memories_ad AFTER DELETE ON memories BEGIN
    DELETE FROM memories_fts WHERE rowid = old.id;
END;

CREATE TRIGGER IF NOT EXISTS memories_au AFTER UPDATE ON memories BEGIN
    DELETE FROM memories_fts WHERE rowid = old.id;
    INSERT INTO memories_fts(rowid, content, tags) VALUES (new.id, new.content, new.tags);
END;
"#;

const MEMORY_COLUMNS: &str =
    "id, content, kind, tags, importance, session_id, created_at, updated_at, deleted_at";

const MEMORY_COLUMNS_QUALIFIED: &str =
    "m.id, m.content, m.kind, m.tags, m.importance, m.session_id, m.created_at, m.updated_at, m.deleted_at";

/// Errors returned by [`Store`].
#[derive(Debug, Error)]
pub enum StoreError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("JSON error: {0}")]
    Serialize(#[from] serde_json::Error),

    #[error("invalid memory: {0}")]
    Validation(#[from] ModelError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("corrupt database: {0}")]
    Corrupt(String),
}

/// Partial update for an existing active memory.
#[derive(Debug, Clone, Default)]
pub struct UpdateMemory {
    pub content: Option<String>,
    pub kind: Option<MemoryKind>,
    pub tags: Option<Vec<String>>,
    pub importance: Option<u8>,
    /// `None` leaves the session id unchanged; `Some(None)` clears it.
    pub session_id: Option<Option<String>>,
}

/// A handle to a Cairn SQLite database. Cheap to use from one process; each
/// method runs a short self-contained query or write.
pub struct Store {
    conn: Connection,
    fts_enabled: bool,
}

impl Store {
    /// Open (or create) a database file. Missing parent directories are created.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        let in_memory = path == Path::new(":memory:");

        if !in_memory {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
        }

        let conn = Connection::open(path)?;
        Self::from_connection(conn, !in_memory)
    }

    /// Open a private in-memory database (used by tests and embedded callers).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::from_connection(conn, false)
    }

    fn from_connection(conn: Connection, file_backed: bool) -> Result<Self, StoreError> {
        conn.busy_timeout(Duration::from_secs(5))?;
        if file_backed {
            // WAL lets the CLI and a long-running MCP server share one database.
            conn.execute_batch(
                "PRAGMA journal_mode = WAL;
                 PRAGMA synchronous = NORMAL;
                 PRAGMA foreign_keys = ON;",
            )?;
        } else {
            conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        }

        conn.execute_batch(SCHEMA_SQL)?;
        let fts_enabled = init_fts(&conn)?;

        Ok(Self { conn, fts_enabled })
    }

    /// Whether the FTS5 index is available for this database.
    pub fn fts_enabled(&self) -> bool {
        self.fts_enabled
    }

    /// Persist a new memory and return the stored record.
    pub fn add(&self, input: NewMemory) -> Result<Memory, StoreError> {
        let id = self.insert(input)?;
        self.fetch_by_id(id, false)?.ok_or_else(|| {
            StoreError::Corrupt(format!(
                "memory {id} disappeared immediately after being inserted"
            ))
        })
    }

    /// Insert an entire batch, rolling back all memories and FTS changes on error.
    pub fn add_batch(
        &self,
        inputs: impl IntoIterator<Item = NewMemory>,
    ) -> Result<usize, StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let mut count = 0;
        for input in inputs {
            self.insert(input)?;
            count += 1;
        }
        tx.commit()?;
        Ok(count)
    }

    fn insert(&self, input: NewMemory) -> Result<i64, StoreError> {
        let input = input.normalized()?;
        let tags_json = serde_json::to_string(&input.tags)?;
        let now = now_utc();

        self.conn.execute(
            "INSERT INTO memories
                (content, kind, tags, importance, session_id, created_at, updated_at, deleted_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, NULL)",
            params![
                input.content,
                input.kind.as_str(),
                tags_json,
                i64::from(input.importance),
                input.session_id,
                now,
            ],
        )?;

        Ok(self.conn.last_insert_rowid())
    }

    /// Search active memories.
    ///
    /// Uses FTS5 with BM25 ranking (higher score is better, weights: content 1.0,
    /// tags 0.25) when available. Degrades to a deterministic, case-insensitive
    /// Unicode substring search when FTS5 is unavailable, when the query contains
    /// no searchable tokens, or when an FTS query fails. An empty query returns
    /// the most recent active memories with score `0.0`.
    pub fn search(
        &self,
        query: &str,
        limit: usize,
        kind: Option<MemoryKind>,
    ) -> Result<Vec<SearchHit>, StoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let trimmed = query.trim();
        if trimmed.is_empty() {
            let memories = self.list(limit, kind)?;
            return Ok(memories
                .into_iter()
                .map(|memory| SearchHit { memory, score: 0.0 })
                .collect());
        }

        if self.fts_enabled {
            if let Some(fts_query) = build_fts_query(trimmed) {
                // Any FTS-level failure (for example an index problem) degrades to LIKE.
                if let Ok(hits) = self.search_fts(trimmed, &fts_query, limit, kind) {
                    return Ok(hits);
                }
            }
        }

        self.search_like(trimmed, limit, kind)
    }

    /// Return the most recent active memories, newest first.
    pub fn list(&self, limit: usize, kind: Option<MemoryKind>) -> Result<Vec<Memory>, StoreError> {
        let (mut sql, mut values) = active_query(kind);
        sql.push_str(" ORDER BY created_at DESC, id DESC LIMIT ?");
        values.push(Value::Integer(sql_limit(limit)));
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(values), parse_memory)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Look up an active memory by id. Soft-deleted records are treated as absent.
    pub fn show(&self, id: i64) -> Result<Option<Memory>, StoreError> {
        self.fetch_by_id(id, true)
    }

    /// Apply a partial update to an active memory. Returns `None` when the
    /// memory does not exist or is already forgotten.
    pub fn update(&self, id: i64, changes: UpdateMemory) -> Result<Option<Memory>, StoreError> {
        // Lock before reading so a waiting metadata edit cannot restore a
        // pre-redaction snapshot after another connection commits.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let Some(current) = self.show(id)? else {
            return Ok(None);
        };
        let merged = NewMemory {
            content: changes.content.unwrap_or(current.content),
            kind: changes.kind.unwrap_or(current.kind),
            tags: changes.tags.unwrap_or(current.tags),
            importance: changes.importance.unwrap_or(current.importance),
            session_id: match changes.session_id {
                Some(value) => value,
                None => current.session_id,
            },
        }
        .normalized()?;
        let tags_json = serde_json::to_string(&merged.tags)?;
        self.conn.execute(
            "UPDATE memories
             SET content = ?1, kind = ?2, tags = ?3, importance = ?4,
                 session_id = ?5, updated_at = ?6
             WHERE id = ?7 AND deleted_at IS NULL",
            params![
                merged.content,
                merged.kind.as_str(),
                tags_json,
                i64::from(merged.importance),
                merged.session_id,
                now_utc(),
                id,
            ],
        )?;
        let updated = self.fetch_by_id(id, true)?;
        tx.commit()?;
        Ok(updated)
    }

    /// Replace a memory's content, clear its tags and session id, and mark it
    /// updated. Returns `false` if the memory is missing or already forgotten.
    pub fn redact(&self, id: i64, replacement: Option<&str>) -> Result<bool, StoreError> {
        let text = replacement
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("[redacted]");
        let changed = self.conn.execute(
            "UPDATE memories
             SET content = ?1, tags = '[]', session_id = NULL, updated_at = ?2
             WHERE id = ?3 AND deleted_at IS NULL",
            params![text, now_utc(), id],
        )?;
        Ok(changed > 0)
    }

    /// Soft-delete a memory. Returns `false` if it does not exist or is already deleted.
    pub fn forget(&self, id: i64) -> Result<bool, StoreError> {
        let now = now_utc();
        let changed = self.conn.execute(
            "UPDATE memories
             SET deleted_at = ?1, updated_at = ?1
             WHERE id = ?2 AND deleted_at IS NULL",
            params![now, id],
        )?;
        Ok(changed > 0)
    }

    /// Export every active memory ordered by id.
    pub fn export(&self) -> Result<Vec<Memory>, StoreError> {
        let sql = format!(
            "SELECT {MEMORY_COLUMNS} FROM memories WHERE deleted_at IS NULL ORDER BY id ASC"
        );
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map([], parse_memory)?;
        let memories = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(memories)
    }

    fn fetch_by_id(&self, id: i64, active_only: bool) -> Result<Option<Memory>, StoreError> {
        let filter = if active_only {
            " AND deleted_at IS NULL"
        } else {
            ""
        };
        let sql = format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE id = ?1{filter}");
        let memory = self
            .conn
            .query_row(&sql, params![id], parse_memory)
            .optional()?;
        Ok(memory)
    }

    fn search_fts(
        &self,
        query: &str,
        fts_query: &str,
        limit: usize,
        kind: Option<MemoryKind>,
    ) -> Result<Vec<SearchHit>, StoreError> {
        // Negate BM25 so a higher score is a better match.
        let mut sql = format!(
            "SELECT {MEMORY_COLUMNS_QUALIFIED}, -bm25(memories_fts, 1.0, 0.25) AS score
             FROM memories_fts
             JOIN memories AS m ON m.id = memories_fts.rowid
             WHERE memories_fts MATCH ? AND m.deleted_at IS NULL"
        );
        let mut values = vec![Value::Text(fts_query.to_owned())];
        if let Some(kind) = kind {
            sql.push_str(" AND m.kind = ?");
            values.push(Value::Text(kind.as_str().to_owned()));
        }
        // unicode61 reduces both names to "c". Verify the literal in content
        // or tags before LIMIT, without losing BM25 ranking or other terms.
        for symbol in ["c++", "c#"] {
            if query
                .split(|ch: char| !ch.is_alphanumeric() && !matches!(ch, '+' | '#'))
                .any(|term| term.eq_ignore_ascii_case(symbol))
            {
                sql.push_str(
                    " AND (instr(lower(m.content), ?) > 0 OR instr(lower(m.tags), ?) > 0)",
                );
                values.push(Value::Text(symbol.to_owned()));
                values.push(Value::Text(symbol.to_owned()));
            }
        }
        sql.push_str(" ORDER BY score DESC, m.created_at DESC, m.id DESC LIMIT ?");
        values.push(Value::Integer(sql_limit(limit)));

        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(values.iter()), |row| {
            let memory = parse_memory(row)?;
            let score: f64 = row.get(9)?;
            Ok(SearchHit { memory, score })
        })?;
        let hits = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(hits)
    }

    /// Stream unsorted rows and retain only the best `limit` matches.
    fn search_like(
        &self,
        query: &str,
        limit: usize,
        kind: Option<MemoryKind>,
    ) -> Result<Vec<SearchHit>, StoreError> {
        let needle = query.to_lowercase();
        let mut hits = BinaryHeap::new();
        let (sql, values) = active_query(kind);
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(values), parse_memory)?;
        for row in rows {
            let memory = row?;
            let content_matches = count_matches(&memory.content, &needle);
            let tag_matches: usize = memory
                .tags
                .iter()
                .map(|tag| count_matches(tag, &needle))
                .sum();

            if content_matches == 0 && tag_matches == 0 {
                continue;
            }

            let score = content_matches as f64
                + tag_matches as f64 * 0.5
                + f64::from(memory.importance) * 0.01;
            let candidate = RankedHit(SearchHit { memory, score });
            if hits.len() < limit {
                hits.push(candidate);
            } else if let Some(mut worst) = hits.peek_mut() {
                if candidate < *worst {
                    *worst = candidate;
                }
            }
        }

        Ok(hits
            .into_sorted_vec()
            .into_iter()
            .map(|hit| hit.0)
            .collect())
    }
}

fn active_query(kind: Option<MemoryKind>) -> (String, Vec<Value>) {
    let mut sql = format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE deleted_at IS NULL");
    let mut values = Vec::new();
    if let Some(kind) = kind {
        sql.push_str(" AND kind = ?");
        values.push(Value::Text(kind.as_str().to_owned()));
    }
    (sql, values)
}

// Best first in sorted order, so the max-heap exposes the worst retained hit.
struct RankedHit(SearchHit);

impl Ord for RankedHit {
    fn cmp(&self, other: &Self) -> Ordering {
        let (a, b) = (&self.0, &other.0);
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.memory.created_at.cmp(&a.memory.created_at))
            .then_with(|| b.memory.id.cmp(&a.memory.id))
    }
}

impl PartialOrd for RankedHit {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for RankedHit {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for RankedHit {}

fn init_fts(conn: &Connection) -> Result<bool, StoreError> {
    match conn.execute_batch(FTS_SCHEMA_SQL) {
        Ok(()) => {
            sync_fts_if_needed(conn)?;
            Ok(true)
        }
        Err(error) if is_fts5_unavailable(&error) => Ok(false),
        Err(error) => Err(StoreError::Sqlite(error)),
    }
}

fn is_fts5_unavailable(error: &rusqlite::Error) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("no such module") || message.contains("unknown module")
}

/// Rebuild the standalone FTS index if its row count drifted from `memories`
/// (for example when an existing database is upgraded to include FTS).
fn sync_fts_if_needed(conn: &Connection) -> Result<(), rusqlite::Error> {
    let memories_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM memories", [], |row| row.get(0))?;
    let fts_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM memories_fts", [], |row| row.get(0))?;

    if memories_count != fts_count {
        let transaction = conn.unchecked_transaction()?;
        transaction.execute("DELETE FROM memories_fts", [])?;
        transaction.execute(
            "INSERT INTO memories_fts(rowid, content, tags)
             SELECT id, content, tags FROM memories",
            [],
        )?;
        transaction.commit()?;
    }

    Ok(())
}

fn parse_memory(row: &Row<'_>) -> rusqlite::Result<Memory> {
    let id: i64 = row.get(0)?;
    let content: String = row.get(1)?;

    let kind_raw: String = row.get(2)?;
    let kind = kind_raw.parse::<MemoryKind>().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, Type::Text, Box::new(error))
    })?;

    let tags_raw: String = row.get(3)?;
    let tags: Vec<String> = serde_json::from_str(&tags_raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(3, Type::Text, Box::new(error))
    })?;

    let importance_raw: i64 = row.get(4)?;
    let importance = match u8::try_from(importance_raw) {
        Ok(value) if (MIN_IMPORTANCE..=MAX_IMPORTANCE).contains(&value) => value,
        _ => {
            return Err(rusqlite::Error::FromSqlConversionFailure(
                4,
                Type::Integer,
                Box::new(ModelError::InvalidImportance(importance_raw)),
            ));
        }
    };

    Ok(Memory {
        id,
        content,
        kind,
        tags,
        importance,
        session_id: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
        deleted_at: row.get(8)?,
    })
}

fn now_utc() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn sql_limit(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

/// Convert a free-form query into a safe FTS5 expression.
///
/// Every whitespace-separated token is wrapped in double quotes (with embedded
/// quotes doubled), so FTS operators such as `OR`, `NOT`, `NEAR`, `*`, `-`, and
/// parentheses are treated as literal phrase text. Tokens without any Unicode
/// alphanumeric character are skipped. `None` means the caller should use the
/// LIKE fallback.
fn build_fts_query(query: &str) -> Option<String> {
    let mut terms = Vec::new();
    for token in query.split_whitespace() {
        if !token.chars().any(char::is_alphanumeric) {
            continue;
        }
        let escaped = token.replace('"', "\"\"");
        terms.push(format!("\"{escaped}\""));
    }

    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" "))
    }
}

fn count_matches(haystack: &str, needle_lower: &str) -> usize {
    if needle_lower.is_empty() {
        return 0;
    }
    haystack.to_lowercase().matches(needle_lower).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_safe_quoted_fts_queries() {
        assert_eq!(
            build_fts_query("rust ownership").as_deref(),
            Some("\"rust\" \"ownership\"")
        );
        assert_eq!(
            build_fts_query("foo OR NEAR(bar) *").as_deref(),
            Some("\"foo\" \"OR\" \"NEAR(bar)\"")
        );
        assert_eq!(
            build_fts_query("say \"hi\"").as_deref(),
            Some("\"say\" \"\"\"hi\"\"\"")
        );
        assert_eq!(build_fts_query("!!! \"\"\" *** ---"), None);
        assert_eq!(build_fts_query("   "), None);
    }

    #[test]
    fn like_fallback_works_when_fts_is_disabled() {
        let mut store = Store::open_in_memory().unwrap();
        store.fts_enabled = false;

        let rust_memory = store
            .add(
                NewMemory::new("Rust ownership rules")
                    .with_tags(["Rust"])
                    .with_importance(4),
            )
            .unwrap();
        store.add(NewMemory::new("Coffee preferences")).unwrap();

        let hits = store.search("rust", 10, None).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].memory.id, rust_memory.id);
        assert!(hits[0].score > 0.0);

        // Rust-side lowercasing handles mixed case and non-ASCII scripts.
        assert_eq!(store.search("RUST", 10, None).unwrap().len(), 1);
        let cyrillic = store.add(NewMemory::new("Привет, мир")).unwrap();
        let hits = store.search("ПРИВЕТ", 10, None).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].memory.id, cyrillic.id);

        // Tags participate in the fallback too.
        let hits = store.search("rus", 10, Some(MemoryKind::Note)).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].memory.id, rust_memory.id);
        assert!(store
            .search("rus", 10, Some(MemoryKind::Fact))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn update_waiting_for_another_writer_preserves_redaction() {
        // The writer commits precisely when the other connection first tries to write.
        thread_local! {
            static WRITER: std::cell::RefCell<Option<Store>> = const { std::cell::RefCell::new(None) };
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared.sqlite");
        let mut store = Store::open(&path).unwrap();
        let writer = Store::open(&path).unwrap();
        let old = store
            .add(
                NewMemory::new("original")
                    .with_tags(["private"])
                    .with_session("session"),
            )
            .unwrap();
        writer.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(writer.redact(old.id, None).unwrap());
        WRITER.replace(Some(writer));
        store
            .conn
            .busy_handler(Some(|_| {
                WRITER
                    .take()
                    .is_some_and(|writer| writer.conn.execute_batch("COMMIT").is_ok())
            }))
            .unwrap();
        let updated = store
            .update(
                old.id,
                UpdateMemory {
                    importance: Some(5),
                    ..Default::default()
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(updated.content, "[redacted]");
        assert!(updated.tags.is_empty());
        assert_eq!(updated.session_id, None);
        assert_eq!(updated.importance, 5);
        assert!(store.search("private", 1, None).unwrap().is_empty());
    }

    #[test]
    fn symbol_terms_filter_content_and_tags_before_fts_limit() {
        let store = Store::open_in_memory().unwrap();
        let cpp = store
            .add(NewMemory::new("A C++ language reference"))
            .unwrap();
        let sharp = store
            .add(NewMemory::new("language guide").with_tags(["c#"]))
            .unwrap();
        for _ in 0..8 {
            store.add(NewMemory::new("C C C language")).unwrap();
        }
        for (query, expected) in [
            ("C++", cpp.id),
            ("C#", sharp.id),
            ("language c#", sharp.id),
            ("language c++", cpp.id),
        ] {
            let hits = store.search(query, 1, Some(MemoryKind::Note)).unwrap();
            assert_eq!(
                hits.iter().map(|hit| hit.memory.id).collect::<Vec<_>>(),
                [expected],
                "{query}"
            );
            assert_eq!(store.search(query, 20, None).unwrap().len(), 1, "{query}");
        }
    }

    #[test]
    fn punctuation_does_not_erase_symbol_terms_before_limit() {
        let store = Store::open_in_memory().unwrap();
        for language in ["C++", "C#", "C"] {
            store
                .add(NewMemory::new(language).with_tags(["Rust"]))
                .unwrap();
        }
        for (query, expected) in [
            ("C++, Rust", "C++"),
            ("Rust «c#»!", "C#"),
            ("[C++].", "C++"),
        ] {
            let hits = store.search(query, 1, None).unwrap();
            assert_eq!(hits[0].memory.content, expected, "{query}");
        }
    }

    #[test]
    fn fallback_retains_only_top_k_with_score_and_recency_ties() {
        let mut store = Store::open_in_memory().unwrap();
        store.fts_enabled = false;
        let best = store
            .add(NewMemory::new("Я я").with_tags(["Я"]).with_importance(5))
            .unwrap();
        for _ in 0..64 {
            store.add(NewMemory::new("я")).unwrap();
        }
        store
            .conn
            .execute("UPDATE memories SET created_at='2001-01-01'", [])
            .unwrap();
        store
            .conn
            .execute("UPDATE memories SET created_at='2002-01-01' WHERE id=2", [])
            .unwrap();
        let hits = store.search("Я", 3, Some(MemoryKind::Note)).unwrap();
        assert_eq!(
            hits.iter()
                .map(|h| (h.memory.id, h.score))
                .collect::<Vec<_>>(),
            [(best.id, 2.55), (2, 1.03), (65, 1.03)]
        );
        assert!(
            hits.capacity() < 16,
            "retained a full result buffer for three hits"
        );
        assert_eq!(store.search("Я", usize::MAX, None).unwrap().len(), 65);
    }

    #[test]
    fn sync_repairs_missing_fts_rows() {
        let store = Store::open_in_memory().unwrap();
        assert!(store.fts_enabled, "bundled SQLite must provide FTS5");

        store.add(NewMemory::new("alpha beta")).unwrap();
        store.conn.execute("DELETE FROM memories_fts", []).unwrap();
        assert!(store.search("alpha", 10, None).unwrap().is_empty());

        sync_fts_if_needed(&store.conn).unwrap();
        let hits = store.search("alpha", 10, None).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].memory.content, "alpha beta");
    }
}
