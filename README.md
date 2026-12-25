# Cairn

[![CI](https://github.com/juzorei/Cairn/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/juzorei/Cairn/actions/workflows/ci.yml)
[![License: AGPL-3.0-only](https://img.shields.io/badge/license-AGPL--3.0--only-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-stable-orange.svg)](https://www.rust-lang.org/)

Local long-term memory engine for AI agents: one SQLite file, deterministic FTS5 search with LIKE fallback, a CLI and an MCP stdio server. No vector database, embeddings, network or LLM calls.

## Why Cairn

- One portable SQLite file you can back up or sync yourself.
- Deterministic search: no embedding model, API key or external service.
- Built for agent workflows: MCP stdio server plus a scriptable CLI.
- Fast, testable and dependency-light.

## Features

- SQLite storage with soft delete and tags.
- FTS5 full-text search with BM25 ranking and deterministic LIKE fallback.
- Kinds: `note`, `fact`, `event`, `preference`; importance 1–5; optional session id.
- CLI: `add`, `search`, `list`, `show`, `forget`, `update`, `redact`, `export`, `import`, `mcp`.
- MCP tools: `cairn_remember`, `cairn_recall`, `cairn_list`, `cairn_forget`.
- JSON / JSONL export and import of active memories.

## Installation

Prebuilt archives are attached to [GitHub Releases](https://github.com/juzorei/Cairn/releases) for Linux (`x86_64-unknown-linux-gnu`, `.tar.gz`) and Windows (`x86_64-pc-windows-msvc`, `.zip`), together with a `cairn-vX.Y.Z-SHA256SUMS.txt` checksum file. Extract the archive and place `cairn` (or `cairn.exe`) on your `PATH`.

To build from source with a stable Rust toolchain:

```bash
git clone https://github.com/juzorei/Cairn.git
cd Cairn
cargo build --release --locked
```

## Quick start

```bash

cairn --db data/cairn.db add "The API uses OAuth2 device flow" --kind fact --tag api
cairn --db data/cairn.db search "OAuth2" --limit 5
cairn --db data/cairn.db list --limit 10
```

## CLI

```text
cairn --db PATH add "text" [--kind note|fact|event|preference] [--tag TAG]... [--importance 1-5] [--session ID]
cairn --db PATH search "query" [--limit 10] [--kind KIND]
cairn --db PATH list [--limit 50] [--kind KIND]
cairn --db PATH show <id>
cairn --db PATH forget <id>
cairn --db PATH update <id> [OPTIONS]
cairn --db PATH redact <id> [--text TEXT]
cairn --db PATH export [--format json|jsonl]
cairn --db PATH import FILE [--format auto|json|jsonl]
cairn --db PATH mcp
```

`import` commits the entire JSON array or JSONL file in one transaction. If any record is invalid (for example, `importance` is outside 1–5) or a write fails, no records from that file are saved.

`update` reads and writes a memory under the same SQLite writer lock. A metadata-only edit cannot restore content, tags or a session ID cleared by a concurrent `redact`.

## MCP server

`cairn --db PATH mcp` runs a newline-delimited JSON-RPC 2.0 server on stdio.

```json
{
  "mcpServers": {
    "cairn": {
      "command": "cairn",
      "args": ["--db", "C:/data/cairn.db", "mcp"]
    }
  }
}
```

## Data model

- `memories` — active and soft-deleted records, tags JSON, importance, session id, timestamps.
- `memories_fts` — FTS5 index synchronized by triggers.
- Search excludes soft-deleted rows; an empty query returns recent memories.
- Full-text search checks `C++` and `C#` literally in content or tags before applying `--limit`, so plain `C` results cannot crowd out the requested language.
- The Unicode substring fallback scans active rows and retains only the requested number of best matches. Each content match contributes 1, each tag match 0.5, and importance adds `0.01 × importance`. Ties favor newer creation times, then higher IDs.

## Limitations

- No embeddings or LLM-based fact extraction.
- No multi-device sync or multi-hop retrieval yet.
- SQLite single-writer model.

## Development

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --all-targets --all-features --locked
```

## License

AGPL-3.0-only. See [`LICENSE`](LICENSE).
