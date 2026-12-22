// Copyright (C) 2026 Cairn contributors.
// SPDX-License-Identifier: AGPL-3.0-only

//! Core data types shared by the storage layer, the CLI, and the MCP server.

use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MIN_IMPORTANCE: u8 = 1;
pub const MAX_IMPORTANCE: u8 = 5;
pub const DEFAULT_IMPORTANCE: u8 = 3;

/// The category of a memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum MemoryKind {
    #[default]
    Note,
    Fact,
    Event,
    Preference,
}

impl MemoryKind {
    pub const ALL: [MemoryKind; 4] = [
        MemoryKind::Note,
        MemoryKind::Fact,
        MemoryKind::Event,
        MemoryKind::Preference,
    ];

    /// Lowercase name used in SQLite, JSON, and on the command line.
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryKind::Note => "note",
            MemoryKind::Fact => "fact",
            MemoryKind::Event => "event",
            MemoryKind::Preference => "preference",
        }
    }
}

impl fmt::Display for MemoryKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for MemoryKind {
    type Err = ModelError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "note" => Ok(MemoryKind::Note),
            "fact" => Ok(MemoryKind::Fact),
            "event" => Ok(MemoryKind::Event),
            "preference" => Ok(MemoryKind::Preference),
            other => Err(ModelError::InvalidKind(other.to_owned())),
        }
    }
}

/// Validation failures for memory data.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ModelError {
    #[error("content must not be empty")]
    EmptyContent,

    #[error(
        "importance must be an integer between {MIN_IMPORTANCE} and {MAX_IMPORTANCE} (got {0})"
    )]
    InvalidImportance(i64),

    #[error("unknown kind '{0}' (expected note, fact, event, or preference)")]
    InvalidKind(String),

    #[error("tags must not be empty strings")]
    EmptyTag,
}

/// Input for creating a new memory. Call [`NewMemory::normalized`] before persisting it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMemory {
    pub content: String,
    pub kind: MemoryKind,
    pub tags: Vec<String>,
    pub importance: u8,
    pub session_id: Option<String>,
}

impl NewMemory {
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            kind: MemoryKind::Note,
            tags: Vec::new(),
            importance: DEFAULT_IMPORTANCE,
            session_id: None,
        }
    }

    pub fn with_kind(mut self, kind: MemoryKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn with_tags<I, S>(mut self, tags: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.tags = tags.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_importance(mut self, importance: u8) -> Self {
        self.importance = importance;
        self
    }

    pub fn with_session(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    /// Trim and validate fields, and de-duplicate tags while preserving their order.
    pub fn normalized(self) -> Result<Self, ModelError> {
        let content = self.content.trim().to_owned();
        if content.is_empty() {
            return Err(ModelError::EmptyContent);
        }

        if !(MIN_IMPORTANCE..=MAX_IMPORTANCE).contains(&self.importance) {
            return Err(ModelError::InvalidImportance(i64::from(self.importance)));
        }

        let mut tags = Vec::with_capacity(self.tags.len());
        let mut seen = HashSet::new();
        for raw_tag in self.tags {
            let tag = raw_tag.trim();
            if tag.is_empty() {
                return Err(ModelError::EmptyTag);
            }
            if seen.insert(tag.to_owned()) {
                tags.push(tag.to_owned());
            }
        }

        let session_id = self
            .session_id
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());

        Ok(Self {
            content,
            kind: self.kind,
            tags,
            importance: self.importance,
            session_id,
        })
    }
}

/// A stored memory record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    pub id: i64,
    pub content: String,
    pub kind: MemoryKind,
    pub tags: Vec<String>,
    pub importance: u8,
    pub session_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
}

/// A memory together with its search relevance score (higher is better).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    #[serde(flatten)]
    pub memory: Memory,
    pub score: f64,
}
