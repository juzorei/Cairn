// Copyright (C) 2026 Cairn contributors.
// SPDX-License-Identifier: AGPL-3.0-only

use cairn::model::{Memory, MemoryKind, ModelError, NewMemory};
use cairn::store::{Store, StoreError};
use chrono::DateTime;

fn add(store: &Store, content: &str) -> Memory {
    store.add(NewMemory::new(content)).unwrap()
}

#[test]
fn add_show_defaults_and_normalization() {
    let store = Store::open_in_memory().unwrap();
    assert!(store.fts_enabled(), "bundled SQLite must provide FTS5");

    let memory = store.add(NewMemory::new("  Remember the milk  ")).unwrap();
    assert_eq!(memory.id, 1);
    assert_eq!(memory.content, "Remember the milk");
    assert_eq!(memory.kind, MemoryKind::Note);
    assert!(memory.tags.is_empty());
    assert_eq!(memory.importance, 3);
    assert_eq!(memory.session_id, None);
    assert_eq!(memory.deleted_at, None);
    assert_eq!(memory.created_at, memory.updated_at);
    assert!(DateTime::parse_from_rfc3339(&memory.created_at).is_ok());
    assert_eq!(store.show(1).unwrap().as_ref(), Some(&memory));
    assert_eq!(store.show(999).unwrap(), None);

    let tagged = store
        .add(
            NewMemory::new("Prefers tea")
                .with_kind(MemoryKind::Preference)
                .with_tags([" drinks ", "tea", "drinks", "hot drinks"])
                .with_importance(5)
                .with_session("  session-42  "),
        )
        .unwrap();
    assert_eq!(tagged.id, 2);
    assert_eq!(tagged.kind, MemoryKind::Preference);
    assert_eq!(tagged.tags, vec!["drinks", "tea", "hot drinks"]);
    assert_eq!(tagged.importance, 5);
    assert_eq!(tagged.session_id.as_deref(), Some("session-42"));
    assert_eq!(store.show(2).unwrap(), Some(tagged));
}

#[test]
fn add_rejects_invalid_input() {
    let store = Store::open_in_memory().unwrap();

    assert!(matches!(
        store.add(NewMemory::new("   ")),
        Err(StoreError::Validation(ModelError::EmptyContent))
    ));
    assert!(matches!(
        store.add(NewMemory::new("x").with_importance(0)),
        Err(StoreError::Validation(ModelError::InvalidImportance(0)))
    ));
    assert!(matches!(
        store.add(NewMemory::new("x").with_importance(6)),
        Err(StoreError::Validation(ModelError::InvalidImportance(6)))
    ));
    assert!(matches!(
        store.add(NewMemory::new("x").with_tags(["ok", "  "])),
        Err(StoreError::Validation(ModelError::EmptyTag))
    ));

    assert!(store.export().unwrap().is_empty());
    assert!(store.list(10, None).unwrap().is_empty());
    assert!(store.search("anything", 10, None).unwrap().is_empty());
}

#[test]
fn search_uses_fts_ranking_kind_filter_and_tags() {
    let store = Store::open_in_memory().unwrap();

    let fact = store
        .add(
            NewMemory::new("Rust ownership and borrowing rules")
                .with_kind(MemoryKind::Fact)
                .with_tags(["rust", "programming"]),
        )
        .unwrap();
    let fact2 = store
        .add(
            NewMemory::new("The Rust compiler enforces memory safety")
                .with_kind(MemoryKind::Fact)
                .with_tags(["rust"]),
        )
        .unwrap();
    let event = store
        .add(
            NewMemory::new("Team standup notes about release planning")
                .with_kind(MemoryKind::Event)
                .with_tags(["meeting"]),
        )
        .unwrap();
    let preference = store
        .add(
            NewMemory::new("Prefers dark roast coffee")
                .with_kind(MemoryKind::Preference)
                .with_tags(["coffee"]),
        )
        .unwrap();

    let hits = store.search("rust", 10, None).unwrap();
    assert_eq!(hits.len(), 2);
    let ids: Vec<i64> = hits.iter().map(|hit| hit.memory.id).collect();
    assert!(ids.contains(&fact.id));
    assert!(ids.contains(&fact2.id));
    assert!(!ids.contains(&event.id));
    assert!(!ids.contains(&preference.id));
    for hit in &hits {
        assert!(
            hit.score > 0.0 && hit.score.is_finite(),
            "unexpected BM25 score: {}",
            hit.score
        );
    }
    assert!(hits.windows(2).all(|pair| pair[0].score >= pair[1].score));

    // FTS tokenization is case-insensitive.
    assert_eq!(store.search("RUST", 10, None).unwrap().len(), 2);

    // Whitespace-separated terms are combined with AND.
    let hits = store.search("rust compiler", 10, None).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory.id, fact2.id);

    // Tags are indexed and searchable.
    let hits = store.search("programming", 10, None).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory.id, fact.id);

    // Kind filter applies to FTS and to empty queries.
    assert!(store
        .search("rust", 10, Some(MemoryKind::Event))
        .unwrap()
        .is_empty());
    let hits = store
        .search("coffee", 10, Some(MemoryKind::Preference))
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory.id, preference.id);
    assert!(store
        .search("coffee", 10, Some(MemoryKind::Fact))
        .unwrap()
        .is_empty());

    assert!(store
        .search("nonexistenttoken", 10, None)
        .unwrap()
        .is_empty());
}

#[test]
fn search_empty_query_and_limits() {
    let store = Store::open_in_memory().unwrap();

    let first = add(&store, "alpha one");
    let second = store
        .add(NewMemory::new("beta two").with_kind(MemoryKind::Fact))
        .unwrap();
    let third = add(&store, "alpha three");
    let fourth = store
        .add(NewMemory::new("gamma four").with_kind(MemoryKind::Event))
        .unwrap();

    let listed = store.list(2, None).unwrap();
    assert_eq!(
        listed.iter().map(|memory| memory.id).collect::<Vec<_>>(),
        vec![fourth.id, third.id]
    );

    let listed = store.list(10, Some(MemoryKind::Note)).unwrap();
    assert_eq!(
        listed.iter().map(|memory| memory.id).collect::<Vec<_>>(),
        vec![third.id, first.id]
    );

    assert!(store.list(0, None).unwrap().is_empty());

    let hits = store.search("", 2, None).unwrap();
    assert_eq!(
        hits.iter().map(|hit| hit.memory.id).collect::<Vec<_>>(),
        vec![fourth.id, third.id]
    );
    assert!(hits.iter().all(|hit| hit.score == 0.0));

    let hits = store
        .search("   \t\n ", 10, Some(MemoryKind::Note))
        .unwrap();
    assert_eq!(
        hits.iter().map(|hit| hit.memory.id).collect::<Vec<_>>(),
        vec![third.id, first.id]
    );
    assert!(hits.iter().all(|hit| hit.score == 0.0));

    let hits = store.search("alpha", 1, None).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(
        hits[0].memory.id, third.id,
        "the newest memory wins a score tie"
    );

    assert!(store.search("alpha", 0, None).unwrap().is_empty());
    assert_eq!(store.list(100, None).unwrap().len(), 4);
    assert!(second.id > first.id);
}

#[test]
fn search_handles_fts_syntax_and_uses_like_fallback() {
    let store = Store::open_in_memory().unwrap();

    let tricky = store
        .add(NewMemory::new(
            "C++ & Rust: \"quoted\" (beta) [x] - * marker --- !!!",
        ))
        .unwrap();
    let other = add(&store, "Plain note about gardening");

    // FTS operators and punctuation are treated literally, never as syntax errors.
    let hits = store.search("C++", 10, None).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory.id, tricky.id);

    let hits = store.search("\"quoted\"", 10, None).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory.id, tricky.id);

    let hits = store.search("rust \"quoted\"", 10, None).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory.id, tricky.id);

    for query in ["\"", "\"\"\"", "*", "(", ")", "foo OR", "NEAR(", ":", "^ -"] {
        let result = store.search(query, 10, None);
        assert!(result.is_ok(), "query {query:?} failed: {result:?}");
        assert!(
            result.unwrap().iter().all(|hit| hit.memory.id != other.id),
            "query {query:?} unexpectedly matched the unrelated note"
        );
    }

    // Queries without any alphanumeric character take the LIKE fallback path.
    let hits = store.search("---", 10, None).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory.id, tricky.id);
    assert!(hits[0].score > 0.0);

    let hits = store.search("!!!", 10, None).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory.id, tricky.id);

    assert!(store.search("???", 10, None).unwrap().is_empty());
}

#[test]
fn forget_soft_deletes_and_hides_memory_everywhere() {
    let store = Store::open_in_memory().unwrap();

    let first = store
        .add(
            NewMemory::new("alpha secret token")
                .with_tags(["private"])
                .with_kind(MemoryKind::Fact),
        )
        .unwrap();
    let second = store
        .add(NewMemory::new("alpha public token").with_kind(MemoryKind::Fact))
        .unwrap();
    let third = add(&store, "unrelated note");

    assert!(store.forget(first.id).unwrap());
    assert!(
        !store.forget(first.id).unwrap(),
        "second forget must be a no-op"
    );
    assert!(!store.forget(9999).unwrap());

    assert_eq!(store.show(first.id).unwrap(), None);
    assert_eq!(store.show(second.id).unwrap().unwrap().id, second.id);

    let hits = store.search("alpha", 10, None).unwrap();
    assert_eq!(
        hits.iter().map(|hit| hit.memory.id).collect::<Vec<_>>(),
        vec![second.id]
    );
    assert!(store.search("secret", 10, None).unwrap().is_empty());
    assert!(store.search("private", 10, None).unwrap().is_empty());

    let hits = store.search("", 10, None).unwrap();
    assert!(!hits.iter().any(|hit| hit.memory.id == first.id));

    let listed = store.list(10, None).unwrap();
    assert_eq!(
        listed.iter().map(|memory| memory.id).collect::<Vec<_>>(),
        vec![third.id, second.id]
    );

    let exported = store.export().unwrap();
    assert_eq!(
        exported.iter().map(|memory| memory.id).collect::<Vec<_>>(),
        vec![second.id, third.id]
    );
    assert!(exported
        .iter()
        .all(|memory| memory.deleted_at.is_none() && memory.created_at == memory.updated_at));
}

#[test]
fn file_database_persists_across_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nested").join("cairn.db");

    let memory = {
        let store = Store::open(&path).unwrap();
        assert!(store.fts_enabled());
        store
            .add(
                NewMemory::new("Durable fact about SQLite")
                    .with_kind(MemoryKind::Fact)
                    .with_tags(["db"])
                    .with_importance(4)
                    .with_session("session"),
            )
            .unwrap()
    };
    assert!(path.exists());

    let store = Store::open(&path).unwrap();
    assert_eq!(store.show(memory.id).unwrap().as_ref(), Some(&memory));

    let hits = store.search("sqlite", 10, None).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].memory, memory);
    assert!(hits[0].score > 0.0);
}
