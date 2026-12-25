// Copyright (C) 2026 juzorei.
// SPDX-License-Identifier: AGPL-3.0-only

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Output, Stdio};

use cairn::cli::{Cli, Command, ExportFormat};
use cairn::model::MemoryKind;
use clap::Parser;
use serde_json::{json, Value};
use tempfile::tempdir;

fn parse(args: &[&str]) -> Cli {
    Cli::try_parse_from(args).unwrap_or_else(|error| panic!("failed to parse {args:?}: {error}"))
}

fn cairn(db: &Path, args: &[&str]) -> Output {
    ProcessCommand::new(env!("CARGO_BIN_EXE_cairn"))
        .arg("--db")
        .arg(db)
        .args(args)
        .output()
        .expect("failed to run cairn binary")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("stdout must be UTF-8")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn parses_add_with_all_options() {
    let cli = parse(&[
        "cairn",
        "--db",
        "/tmp/cairn.db",
        "add",
        "Remember this",
        "--kind",
        "fact",
        "--tag",
        "rust",
        "--tag",
        "lang",
        "--importance",
        "5",
        "--session",
        "session-1",
    ]);

    assert_eq!(cli.db, PathBuf::from("/tmp/cairn.db"));
    match cli.command {
        Command::Add(args) => {
            assert_eq!(args.content, "Remember this");
            assert_eq!(args.kind, MemoryKind::Fact);
            assert_eq!(args.tags, vec!["rust", "lang"]);
            assert_eq!(args.importance, 5);
            assert_eq!(args.session.as_deref(), Some("session-1"));
        }
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn parses_defaults_and_requires_db_before_subcommand() {
    let cli = parse(&["cairn", "--db", "relative/cairn.db", "add", "hello"]);
    assert_eq!(cli.db, PathBuf::from("relative/cairn.db"));
    assert!(
        Cli::try_parse_from(["cairn", "add", "hello", "--db", "relative/cairn.db"]).is_err(),
        "--db is a top-level option and must precede the subcommand"
    );
    match cli.command {
        Command::Add(args) => {
            assert_eq!(args.content, "hello");
            assert_eq!(args.kind, MemoryKind::Note);
            assert!(args.tags.is_empty());
            assert_eq!(args.importance, 3);
            assert_eq!(args.session, None);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    let cli = parse(&["cairn", "--db", "m.db", "search", "rust memory"]);
    match cli.command {
        Command::Search(args) => {
            assert_eq!(args.query, "rust memory");
            assert_eq!(args.limit, 10);
            assert_eq!(args.kind, None);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    let cli = parse(&[
        "cairn",
        "--db",
        "m.db",
        "search",
        "rust",
        "--limit",
        "3",
        "--kind",
        "preference",
    ]);
    match cli.command {
        Command::Search(args) => {
            assert_eq!(args.query, "rust");
            assert_eq!(args.limit, 3);
            assert_eq!(args.kind, Some(MemoryKind::Preference));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    let cli = parse(&["cairn", "--db", "m.db", "list"]);
    match cli.command {
        Command::List(args) => {
            assert_eq!(args.limit, 50);
            assert_eq!(args.kind, None);
        }
        other => panic!("unexpected command: {other:?}"),
    }

    let cli = parse(&[
        "cairn", "--db", "m.db", "list", "--limit", "7", "--kind", "event",
    ]);
    match cli.command {
        Command::List(args) => {
            assert_eq!(args.limit, 7);
            assert_eq!(args.kind, Some(MemoryKind::Event));
        }
        other => panic!("unexpected command: {other:?}"),
    }

    let cli = parse(&["cairn", "--db", "m.db", "show", "42"]);
    assert!(matches!(cli.command, Command::Show { id: 42 }));

    let cli = parse(&["cairn", "--db", "m.db", "forget", "9"]);
    assert!(matches!(cli.command, Command::Forget { id: 9 }));

    let cli = parse(&["cairn", "--db", "m.db", "export"]);
    assert!(matches!(
        cli.command,
        Command::Export(args) if args.format == ExportFormat::Json
    ));

    let cli = parse(&["cairn", "--db", "m.db", "export", "--format", "jsonl"]);
    assert!(matches!(
        cli.command,
        Command::Export(args) if args.format == ExportFormat::Jsonl
    ));

    let cli = parse(&["cairn", "--db", "m.db", "mcp"]);
    assert!(matches!(cli.command, Command::Mcp));
}

#[test]
fn rejects_invalid_cli_arguments() {
    let invalid: &[&[&str]] = &[
        &["cairn", "add", "hello"],
        &["cairn", "--db", "m.db"],
        &["cairn", "--db", "m.db", "add"],
        &["cairn", "--db", "m.db", "add", "hello", "--importance", "0"],
        &["cairn", "--db", "m.db", "add", "hello", "--importance", "6"],
        &[
            "cairn",
            "--db",
            "m.db",
            "add",
            "hello",
            "--importance",
            "high",
        ],
        &["cairn", "--db", "m.db", "add", "hello", "--kind", "secret"],
        &["cairn", "--db", "m.db", "search", "hello", "--limit", "-1"],
        &[
            "cairn", "--db", "m.db", "search", "hello", "--limit", "many",
        ],
        &[
            "cairn", "--db", "m.db", "search", "hello", "--kind", "bogus",
        ],
        &["cairn", "--db", "m.db", "list", "--limit", "nope"],
        &["cairn", "--db", "m.db", "show", "0"],
        &["cairn", "--db", "m.db", "show", "-1"],
        &["cairn", "--db", "m.db", "show", "abc"],
        &["cairn", "--db", "m.db", "forget", "0"],
        &["cairn", "--db", "m.db", "export", "--format", "xml"],
    ];

    for args in invalid {
        assert!(
            Cli::try_parse_from(*args).is_err(),
            "expected a parse error for {args:?}"
        );
    }
}

#[test]
fn cli_end_to_end_workflow() {
    let directory = tempdir().unwrap();
    let db = directory.path().join("data").join("cairn.db");

    let output = cairn(
        &db,
        &[
            "add",
            "Rust ownership prevents data races",
            "--kind",
            "fact",
            "--tag",
            "rust",
            "--tag",
            "ownership",
            "--importance",
            "4",
            "--session",
            "s1",
        ],
    );
    assert!(output.status.success(), "add failed: {}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "1");

    let output = cairn(&db, &["add", "Buy oat milk", "--importance", "2"]);
    assert!(output.status.success(), "add failed: {}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "2");

    let output = cairn(&db, &["search", "ownership"]);
    assert!(
        output.status.success(),
        "search failed: {}",
        stderr(&output)
    );
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "search output: {text:?}");
    let columns: Vec<&str> = lines[0].split('\t').collect();
    assert_eq!(columns.len(), 5, "columns: {columns:?}");
    assert_eq!(columns[0], "1");
    assert_eq!(columns[1], "fact");
    assert!(chrono::DateTime::parse_from_rfc3339(columns[2]).is_ok());
    assert!(columns[3].parse::<f64>().unwrap() > 0.0);
    assert_eq!(columns[4], "Rust ownership prevents data races");

    let output = cairn(&db, &["search", "nothinglikethis"]);
    assert!(output.status.success());
    assert_eq!(stdout(&output), "");

    let output = cairn(&db, &["list", "--limit", "1"]);
    assert!(output.status.success(), "list failed: {}", stderr(&output));
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1);
    let columns: Vec<&str> = lines[0].split('\t').collect();
    assert_eq!(columns.len(), 6);
    assert_eq!(columns[0], "2");
    assert_eq!(columns[1], "note");
    assert_eq!(columns[3], "2");
    assert_eq!(columns[4], "-");
    assert_eq!(columns[5], "Buy oat milk");

    let output = cairn(&db, &["show", "1"]);
    assert!(output.status.success(), "show failed: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("id: 1\n"));
    assert!(text.contains("kind: fact\n"));
    assert!(text.contains("importance: 4\n"));
    assert!(text.contains("tags: rust, ownership\n"));
    assert!(text.contains("session_id: s1\n"));
    assert!(text.contains("content:\nRust ownership prevents data races\n"));

    let output = cairn(&db, &["forget", "1"]);
    assert!(
        output.status.success(),
        "forget failed: {}",
        stderr(&output)
    );
    assert!(stdout(&output).contains("#1"));

    let output = cairn(&db, &["show", "1"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("not found"));

    let output = cairn(&db, &["forget", "1"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("already been forgotten"));

    let output = cairn(&db, &["search", "ownership"]);
    assert!(output.status.success());
    assert_eq!(stdout(&output), "");

    let output = cairn(&db, &["export"]);
    assert!(
        output.status.success(),
        "export failed: {}",
        stderr(&output)
    );
    let exported: Value = serde_json::from_str(&stdout(&output)).unwrap();
    let records = exported.as_array().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["id"], json!(2));
    assert_eq!(records[0]["content"], "Buy oat milk");
    assert_eq!(records[0]["kind"], "note");
    assert_eq!(records[0]["tags"], json!([]));
    assert_eq!(records[0]["importance"], json!(2));
    assert_eq!(records[0]["session_id"], Value::Null);
    assert_eq!(records[0]["deleted_at"], Value::Null);

    let output = cairn(&db, &["export", "--format", "jsonl"]);
    assert!(output.status.success());
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1);
    let record: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(record["id"], json!(2));
    assert_eq!(record["content"], "Buy oat milk");

    let output = cairn(&db, &["add", "x", "--importance", "9"]);
    assert!(!output.status.success());
}

#[test]
fn cli_mcp_stdio_end_to_end() {
    let directory = tempdir().unwrap();
    let db = directory.path().join("mcp.db");

    let mut child = ProcessCommand::new(env!("CARGO_BIN_EXE_cairn"))
        .arg("--db")
        .arg(&db)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn cairn mcp");

    let requests = [
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "e2e", "version": "1" }
            }
        }),
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "cairn_remember",
                "arguments": {
                    "content": "MCP process memory",
                    "kind": "fact",
                    "tags": ["mcp"]
                }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "cairn_recall",
                "arguments": { "query": "process" }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "cairn_forget",
                "arguments": { "id": 1 }
            }
        }),
    ];

    {
        let stdin = child.stdin.as_mut().expect("piped stdin");
        for request in &requests {
            writeln!(stdin, "{request}").expect("write request");
        }
    }
    drop(child.stdin.take());

    let output = child.wait_with_output().expect("wait for cairn mcp");
    assert!(
        output.status.success(),
        "MCP server failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stderr_text = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr_text.contains("MCP server listening"),
        "stderr log missing: {stderr_text}"
    );

    let stdout_text = String::from_utf8(output.stdout).expect("stdout must be UTF-8");
    let lines: Vec<&str> = stdout_text.lines().collect();
    assert_eq!(lines.len(), 5, "stdout: {stdout_text:?}");
    let responses: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).expect("stdout must contain only JSON-RPC"))
        .collect();

    assert_eq!(responses[0]["id"], json!(1));
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], json!("cairn"));
    assert_eq!(responses[1]["id"], json!(2));
    assert_eq!(responses[1]["result"]["tools"].as_array().unwrap().len(), 4);

    assert_eq!(responses[2]["id"], json!(3));
    assert_eq!(responses[2]["result"]["isError"], json!(false));
    let stored: Value = serde_json::from_str(
        responses[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(stored["id"], json!(1));
    assert_eq!(stored["kind"], json!("fact"));
    assert_eq!(stored["tags"], json!(["mcp"]));

    assert_eq!(responses[3]["id"], json!(4));
    assert_eq!(responses[3]["result"]["isError"], json!(false));
    let recalled: Value = serde_json::from_str(
        responses[3]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(recalled.as_array().unwrap().len(), 1);
    assert_eq!(recalled[0]["content"], json!("MCP process memory"));
    assert!(recalled[0]["score"].as_f64().unwrap() > 0.0);

    assert_eq!(responses[4]["id"], json!(5));
    assert_eq!(responses[4]["result"]["isError"], json!(false));

    // The same SQLite file is usable by later CLI invocations.
    let output = cairn(&db, &["list"]);
    assert!(output.status.success(), "list failed: {}", stderr(&output));
    assert_eq!(stdout(&output), "", "forgotten memory must not be listed");

    let output = cairn(&db, &["add", "After MCP"]);
    assert!(output.status.success(), "add failed: {}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "2");
}

#[test]
fn imports_json_and_jsonl_exports() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("source.db");
    let target_json = dir.path().join("target-json.db");
    let target_jsonl = dir.path().join("target-jsonl.db");

    for args in [
        vec![
            "add",
            "First memory",
            "--kind",
            "fact",
            "--tag",
            "api",
            "--importance",
            "5",
        ],
        vec!["add", "Second memory", "--session", "s1"],
    ] {
        let output = cairn(&source, &args);
        assert!(output.status.success(), "add failed: {}", stderr(&output));
    }

    let output = cairn(&source, &["export"]);
    assert!(output.status.success());
    let json_path = dir.path().join("export.json");
    std::fs::write(&json_path, stdout(&output)).unwrap();
    let output = cairn(&target_json, &["import", json_path.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "import failed: {}",
        stderr(&output)
    );
    assert!(stdout(&output).contains("Imported 2 memories."));
    let list = cairn(&target_json, &["list"]);
    let text = stdout(&list);
    assert!(text.contains("First memory"));
    assert!(text.contains("Second memory"));

    let output = cairn(&source, &["export", "--format", "jsonl"]);
    assert!(output.status.success());
    let jsonl_path = dir.path().join("export.jsonl");
    std::fs::write(&jsonl_path, stdout(&output)).unwrap();
    let output = cairn(&target_jsonl, &["import", jsonl_path.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "import failed: {}",
        stderr(&output)
    );
    assert_eq!(stdout(&cairn(&target_jsonl, &["list"])).lines().count(), 2);
}

fn assert_import_rollback(input: &str, format: &str) {
    let dir = tempdir().unwrap();
    let db = dir.path().join("db.sqlite");
    let file = dir.path().join(format!("bad.{format}"));
    std::fs::write(&file, input).unwrap();
    assert!(cairn(&db, &["add", "existing"]).status.success());
    let before = stdout(&cairn(&db, &["export"]));
    let output = cairn(&db, &["import", file.to_str().unwrap(), "--format", format]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("importance"),
        "{}",
        stderr(&output)
    );
    assert_eq!(stdout(&cairn(&db, &["export"])), before);
}

#[test]
fn import_rolls_back_json_on_invalid_second_importance() {
    assert_import_rollback(
        r#"[{"content":"first"},{"content":"second","importance":0}]"#,
        "json",
    );
}

#[test]
fn import_rolls_back_jsonl_on_invalid_second_importance() {
    assert_import_rollback(
        r#"{"content":"first"}
{"content":"second","importance":6}"#,
        "jsonl",
    );
}

#[test]
fn import_rejects_invalid_json_and_empty_files() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("db.sqlite");
    let bad = dir.path().join("bad.jsonl");
    std::fs::write(&bad, "{\"content\":\"ok\"}\nnot-json\n").unwrap();
    let output = cairn(&db, &["import", bad.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("failed to parse JSONL line 2"));

    let empty = dir.path().join("empty.json");
    std::fs::write(&empty, "   \n").unwrap();
    let output = cairn(&db, &["import", empty.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("empty"));

    let output = cairn(&db, &["add", "kept"]);
    assert!(output.status.success());
    let output = cairn(&db, &["import", bad.to_str().unwrap()]);
    assert!(!output.status.success());
    assert_eq!(stdout(&cairn(&db, &["list"])).lines().count(), 1);
}

#[test]
fn parses_import_command() {
    let cli = parse(&[
        "cairn",
        "--db",
        "m.db",
        "import",
        "memories.jsonl",
        "--format",
        "jsonl",
    ]);
    match cli.command {
        Command::Import(args) => {
            assert_eq!(args.file, PathBuf::from("memories.jsonl"));
            assert_eq!(args.format, cairn::cli::ImportFormat::Jsonl);
        }
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn update_and_redact_work_end_to_end() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("db.sqlite");
    let output = cairn(
        &db,
        &["add", "Original text", "--tag", "old", "--session", "s1"],
    );
    assert!(output.status.success());
    let id = stdout(&output).trim().to_string();

    let output = cairn(
        &db,
        &[
            "update",
            &id,
            "--content",
            "Updated text",
            "--kind",
            "fact",
            "--tag",
            "new",
            "--importance",
            "5",
            "--clear-session",
        ],
    );
    assert!(
        output.status.success(),
        "update failed: {}",
        stderr(&output)
    );
    let show = stdout(&cairn(&db, &["show", &id]));
    assert!(show.contains("Updated text"));
    assert!(show.contains("kind: fact"));
    assert!(show.contains("importance: 5"));
    assert!(show.contains("tags: new"));
    assert!(show.contains("session_id: -"));
    assert_eq!(
        stdout(&cairn(&db, &["search", "Updated"])).lines().count(),
        1
    );
    assert_eq!(
        stdout(&cairn(&db, &["search", "Original"])).lines().count(),
        0
    );

    let output = cairn(&db, &["update", &id, "--tag", "x", "--clear-tags"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("cannot be used together"));

    let output = cairn(&db, &["update", "999", "--content", "x"]);
    assert!(!output.status.success());

    let output = cairn(&db, &["redact", &id]);
    assert!(
        output.status.success(),
        "redact failed: {}",
        stderr(&output)
    );
    let show = stdout(&cairn(&db, &["show", &id]));
    assert!(show.contains("[redacted]"));
    assert!(show.contains("tags: -"));
    assert!(show.contains("session_id: -"));
    assert_eq!(
        stdout(&cairn(&db, &["search", "Updated"])).lines().count(),
        0
    );

    let output = cairn(&db, &["redact", &id, "--text", "Removed"]);
    assert!(output.status.success());
    assert!(stdout(&cairn(&db, &["show", &id])).contains("Removed"));
}

#[test]
fn parses_update_and_redact() {
    let cli = parse(&["cairn", "--db", "m.db", "update", "5", "--content", "new"]);
    assert!(matches!(cli.command, Command::Update(_)));
    let cli = parse(&["cairn", "--db", "m.db", "redact", "5", "--text", "gone"]);
    assert!(matches!(cli.command, Command::Redact { id: 5, .. }));
}
