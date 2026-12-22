# Cairn

Local long-term memory engine for AI agents: one SQLite file, deterministic FTS5 search with LIKE fallback, a CLI and an MCP stdio server. No vector database, embeddings, network or LLM calls.

## Build

```bash
cargo build --release
```

## CLI

```bash
cairn --db data/cairn.db add "text" [--kind note|fact|event|preference] [--tag TAG] [--importance 1-5] [--session ID]
cairn --db data/cairn.db search "query" [--limit 10] [--kind KIND]
cairn --db data/cairn.db list [--limit 50] [--kind KIND]
cairn --db data/cairn.db show <id>
cairn --db data/cairn.db forget <id>
cairn --db data/cairn.db export [--format json|jsonl]
cairn --db data/cairn.db mcp
```

## MCP server

`cairn --db PATH mcp` runs a newline-delimited JSON-RPC 2.0 server on stdio with tools:

- `cairn_remember`
- `cairn_recall`
- `cairn_list`
- `cairn_forget`

Example client configuration:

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

## Limitations

- No embeddings or LLM-based extraction.
- No multi-device sync or multi-hop retrieval.

## License

AGPL-3.0-only. See `LICENSE`.
