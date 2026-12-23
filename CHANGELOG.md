# Changelog

All notable changes to Cairn are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [1.0.0] - 2026-12-23

### Added
- SQLite-backed long-term memory store with soft delete, kinds (`note`, `fact`, `event`, `preference`), tags, importance 1–5 and optional session id.
- Deterministic FTS5 full-text search with BM25 ranking and LIKE fallback.
- CLI commands: `add`, `search`, `list`, `show`, `forget`, `update`, `redact`, `export`, `import`, `mcp`.
- JSON and JSON Lines export/import with format auto-detection.
- MCP stdio server exposing `cairn_remember`, `cairn_recall`, `cairn_list` and `cairn_forget`.
- Integration and unit test suites covering store behavior, CLI and MCP protocol.
- CI across Linux and Windows; tagged release workflow with Linux/Windows archives and checksums.

### Changed
- Version 1.0.0.
