// Copyright (C) 2026 juzorei.
// SPDX-License-Identifier: AGPL-3.0-only

//! Command-line interface and command dispatch.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use serde::Deserialize;

use crate::mcp::McpServer;
use crate::model::{MemoryKind, NewMemory, SearchHit};
use crate::store::{Store, UpdateMemory};

#[derive(Debug, Parser)]
#[command(
    name = "cairn",
    version,
    about = "Local, deterministic long-term memory for AI agents",
    long_about = "Cairn stores memories in a single local SQLite file and exposes them through \
                  a CLI and an MCP stdio server. No embeddings, no network, no LLM calls."
)]
pub struct Cli {
    /// Path to the SQLite database file.
    #[arg(long, value_name = "PATH")]
    pub db: PathBuf,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Store a memory and print its numeric id.
    Add(AddArgs),

    /// Search active memories (FTS5/BM25, with a LIKE fallback).
    Search(SearchArgs),

    /// List recent active memories, newest first.
    List(ListArgs),

    /// Show a single active memory by id.
    Show {
        /// Memory id.
        #[arg(value_name = "ID", value_parser = parse_positive_id)]
        id: i64,
    },

    /// Soft-delete a memory by id.
    Forget {
        /// Memory id.
        #[arg(value_name = "ID", value_parser = parse_positive_id)]
        id: i64,
    },

    /// Update fields of an active memory.
    Update(UpdateArgs),

    /// Replace a memory's content and clear tags/session id.
    Redact {
        /// Memory id.
        #[arg(value_name = "ID", value_parser = parse_positive_id)]
        id: i64,
        /// Replacement text (default: [redacted]).
        #[arg(long, value_name = "TEXT")]
        text: Option<String>,
    },

    /// Export all active memories.
    Export(ExportArgs),

    /// Import memories from JSON or JSONL.
    Import(ImportArgs),

    /// Run the MCP server over stdio (newline-delimited JSON-RPC 2.0).
    Mcp,
}

#[derive(Debug, Clone, Args)]
pub struct AddArgs {
    /// Text of the memory.
    #[arg(value_name = "TEXT")]
    pub content: String,

    /// Memory category.
    #[arg(long, value_enum, default_value = "note", value_name = "KIND")]
    pub kind: MemoryKind,

    /// Tag to attach; may be repeated.
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,

    /// Importance from 1 (low) to 5 (high).
    #[arg(
        long,
        default_value = "3",
        value_name = "N",
        value_parser = parse_importance
    )]
    pub importance: u8,

    /// Optional caller-defined session identifier.
    #[arg(long, value_name = "ID")]
    pub session: Option<String>,
}

#[derive(Debug, Clone, Args)]
pub struct SearchArgs {
    /// Search query. Whitespace-separated terms are combined with AND.
    #[arg(value_name = "QUERY")]
    pub query: String,

    /// Maximum number of results.
    #[arg(long, default_value_t = 10, value_name = "N")]
    pub limit: usize,

    /// Restrict results to one category.
    #[arg(long, value_enum, value_name = "KIND")]
    pub kind: Option<MemoryKind>,
}

#[derive(Debug, Clone, Args)]
pub struct ListArgs {
    /// Maximum number of memories to return.
    #[arg(long, default_value_t = 50, value_name = "N")]
    pub limit: usize,

    /// Restrict results to one category.
    #[arg(long, value_enum, value_name = "KIND")]
    pub kind: Option<MemoryKind>,
}

#[derive(Debug, Clone, Args)]
pub struct UpdateArgs {
    /// Memory id.
    #[arg(value_name = "ID", value_parser = parse_positive_id)]
    pub id: i64,

    /// New content.
    #[arg(long, value_name = "TEXT")]
    pub content: Option<String>,

    /// New category.
    #[arg(long, value_enum, value_name = "KIND")]
    pub kind: Option<MemoryKind>,

    /// Replace tags with these values (repeatable).
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,

    /// Remove all tags.
    #[arg(long)]
    pub clear_tags: bool,

    /// New importance from 1 to 5.
    #[arg(long, value_name = "N", value_parser = parse_importance)]
    pub importance: Option<u8>,

    /// Set the session identifier.
    #[arg(long, value_name = "ID")]
    pub session: Option<String>,

    /// Clear the session identifier.
    #[arg(long)]
    pub clear_session: bool,
}

#[derive(Debug, Clone, Args)]
pub struct ExportArgs {
    /// Output format.
    #[arg(long, value_enum, default_value = "json", value_name = "FORMAT")]
    pub format: ExportFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ExportFormat {
    Json,
    Jsonl,
}

#[derive(Debug, Clone, Args)]
pub struct ImportArgs {
    /// Path to a JSON array or JSONL file.
    #[arg(value_name = "FILE")]
    pub file: PathBuf,

    /// Input format; auto detects JSON array vs JSONL.
    #[arg(long, value_enum, default_value = "auto", value_name = "FORMAT")]
    pub format: ImportFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ImportFormat {
    Auto,
    Json,
    Jsonl,
}

#[derive(Debug, Deserialize)]
struct ImportRecord {
    content: String,
    #[serde(default)]
    kind: MemoryKind,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default = "default_importance")]
    importance: u8,
    #[serde(default)]
    session_id: Option<String>,
}

fn default_importance() -> u8 {
    3
}

fn parse_importance(value: &str) -> std::result::Result<u8, String> {
    let parsed: u8 = value
        .parse()
        .map_err(|_| "importance must be an integer between 1 and 5".to_owned())?;
    if (1..=5).contains(&parsed) {
        Ok(parsed)
    } else {
        Err(format!(
            "importance must be an integer between 1 and 5 (got {value})"
        ))
    }
}

fn parse_positive_id(value: &str) -> std::result::Result<i64, String> {
    let parsed: i64 = value
        .parse()
        .map_err(|_| "id must be a positive integer".to_owned())?;
    if parsed >= 1 {
        Ok(parsed)
    } else {
        Err(format!("id must be a positive integer (got {value})"))
    }
}

/// Open the database and execute the parsed command.
pub fn run(cli: Cli) -> Result<()> {
    let Cli { db, command } = cli;
    let store =
        Store::open(&db).with_context(|| format!("failed to open database {}", db.display()))?;

    match command {
        Command::Add(args) => cmd_add(&store, args),
        Command::Search(args) => cmd_search(&store, args),
        Command::List(args) => cmd_list(&store, args),
        Command::Show { id } => cmd_show(&store, id),
        Command::Forget { id } => cmd_forget(&store, id),
        Command::Update(args) => cmd_update(&store, args),
        Command::Redact { id, text } => cmd_redact(&store, id, text),
        Command::Export(args) => cmd_export(&store, args),
        Command::Import(args) => cmd_import(&store, args),
        Command::Mcp => cmd_mcp(store, &db),
    }
}

fn cmd_add(store: &Store, args: AddArgs) -> Result<()> {
    let memory = store
        .add(NewMemory {
            content: args.content,
            kind: args.kind,
            tags: args.tags,
            importance: args.importance,
            session_id: args.session,
        })
        .context("failed to add memory")?;

    println!("{}", memory.id);
    Ok(())
}

fn cmd_search(store: &Store, args: SearchArgs) -> Result<()> {
    let hits = store
        .search(&args.query, args.limit, args.kind)
        .context("failed to search memories")?;

    let stdout = io::stdout();
    let mut out = stdout.lock();
    for hit in &hits {
        write_search_hit(&mut out, hit)?;
    }
    Ok(())
}

fn cmd_list(store: &Store, args: ListArgs) -> Result<()> {
    let memories = store
        .list(args.limit, args.kind)
        .context("failed to list memories")?;

    let stdout = io::stdout();
    let mut out = stdout.lock();
    for memory in &memories {
        writeln!(
            out,
            "{}\t{}\t{}\t{}\t{}\t{}",
            memory.id,
            memory.kind,
            memory.created_at,
            memory.importance,
            tags_or_dash(&memory.tags, ","),
            single_line(&memory.content)
        )?;
    }
    Ok(())
}

fn cmd_show(store: &Store, id: i64) -> Result<()> {
    let Some(memory) = store.show(id).context("failed to load memory")? else {
        bail!("memory #{id} was not found");
    };

    let stdout = io::stdout();
    let mut out = stdout.lock();
    writeln!(out, "id: {}", memory.id)?;
    writeln!(out, "kind: {}", memory.kind)?;
    writeln!(out, "importance: {}", memory.importance)?;
    writeln!(out, "tags: {}", tags_or_dash(&memory.tags, ", "))?;
    writeln!(
        out,
        "session_id: {}",
        memory.session_id.as_deref().unwrap_or("-")
    )?;
    writeln!(out, "created_at: {}", memory.created_at)?;
    writeln!(out, "updated_at: {}", memory.updated_at)?;
    writeln!(out, "content:")?;
    writeln!(out, "{}", memory.content)?;
    Ok(())
}

fn cmd_forget(store: &Store, id: i64) -> Result<()> {
    if store.forget(id).context("failed to forget memory")? {
        println!("Forgotten memory #{id}.");
        Ok(())
    } else {
        bail!("memory #{id} was not found or has already been forgotten");
    }
}

fn cmd_update(store: &Store, args: UpdateArgs) -> Result<()> {
    if args.session.is_some() && args.clear_session {
        bail!("--session and --clear-session cannot be used together");
    }
    if !args.tags.is_empty() && args.clear_tags {
        bail!("--tag and --clear-tags cannot be used together");
    }
    let tags = if args.clear_tags {
        Some(Vec::new())
    } else if !args.tags.is_empty() {
        Some(args.tags)
    } else {
        None
    };
    let session_id = if args.clear_session {
        Some(None)
    } else {
        args.session.map(Some)
    };
    let updated = store
        .update(
            args.id,
            UpdateMemory {
                content: args.content,
                kind: args.kind,
                tags,
                importance: args.importance,
                session_id,
            },
        )
        .context("failed to update memory")?;
    if updated.is_none() {
        bail!("memory #{} was not found or has been forgotten", args.id);
    }
    println!("Updated memory #{}.", args.id);
    Ok(())
}

fn cmd_redact(store: &Store, id: i64, text: Option<String>) -> Result<()> {
    if !store
        .redact(id, text.as_deref())
        .context("failed to redact memory")?
    {
        bail!("memory #{id} was not found or has been forgotten");
    }
    println!("Redacted memory #{id}.");
    Ok(())
}

fn cmd_export(store: &Store, args: ExportArgs) -> Result<()> {
    let memories = store.export().context("failed to export memories")?;

    let stdout = io::stdout();
    let mut out = stdout.lock();
    match args.format {
        ExportFormat::Json => {
            serde_json::to_writer_pretty(&mut out, &memories)?;
            writeln!(out)?;
        }
        ExportFormat::Jsonl => {
            for memory in &memories {
                serde_json::to_writer(&mut out, memory)?;
                writeln!(out)?;
            }
        }
    }
    Ok(())
}

fn cmd_import(store: &Store, args: ImportArgs) -> Result<()> {
    let raw = std::fs::read_to_string(&args.file)
        .with_context(|| format!("failed to read {}", args.file.display()))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("import file is empty");
    }
    let format = match args.format {
        ImportFormat::Auto => {
            if trimmed.starts_with('[') {
                ImportFormat::Json
            } else {
                ImportFormat::Jsonl
            }
        }
        other => other,
    };
    let records: Vec<ImportRecord> = match format {
        ImportFormat::Json => {
            serde_json::from_str(trimmed).context("failed to parse JSON array")?
        }
        ImportFormat::Jsonl | ImportFormat::Auto => {
            let mut records = Vec::new();
            for (index, line) in raw.lines().enumerate() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let record: ImportRecord = serde_json::from_str(line)
                    .with_context(|| format!("failed to parse JSONL line {}", index + 1))?;
                records.push(record);
            }
            records
        }
    };
    if records.is_empty() {
        bail!("import file contains no memories");
    }
    let mut imported = 0usize;
    for record in records {
        store
            .add(NewMemory {
                content: record.content,
                kind: record.kind,
                tags: record.tags,
                importance: record.importance,
                session_id: record.session_id,
            })
            .context("failed to import memory")?;
        imported += 1;
    }
    println!("Imported {imported} memories.");
    Ok(())
}

fn cmd_mcp(store: Store, db: &Path) -> Result<()> {
    // Diagnostics go to stderr only; stdout is reserved for JSON-RPC frames.
    eprintln!(
        "cairn {}: MCP server listening on stdio (db: {})",
        env!("CARGO_PKG_VERSION"),
        db.display()
    );

    let mut server = McpServer::new(store);
    let stdin = io::stdin();
    let stdout = io::stdout();
    server
        .serve(stdin.lock(), stdout.lock())
        .context("MCP stdio server failed")
}

fn write_search_hit(out: &mut impl Write, hit: &SearchHit) -> io::Result<()> {
    writeln!(
        out,
        "{}\t{}\t{}\t{}\t{}",
        hit.memory.id,
        hit.memory.kind,
        hit.memory.created_at,
        format_score(hit.score),
        single_line(&hit.memory.content)
    )
}

/// FTS5 clamps IDF to `1e-6` when a term occurs in half of a tiny corpus, so a
/// fixed 4-decimal format would display real matches as `0.0000`. Use scientific
/// notation for tiny scores and 4 decimals otherwise.
fn format_score(score: f64) -> String {
    let magnitude = score.abs();
    if magnitude == 0.0 {
        "0.0000".to_owned()
    } else if magnitude < 0.001 {
        format!("{score:.3e}")
    } else {
        format!("{score:.4}")
    }
}

fn single_line(content: &str) -> String {
    content.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tags_or_dash(tags: &[String], separator: &str) -> String {
    if tags.is_empty() {
        "-".to_owned()
    } else {
        tags.join(separator)
    }
}
