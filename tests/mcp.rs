// Copyright (C) 2026 Cairn contributors.
// SPDX-License-Identifier: AGPL-3.0-only

use cairn::mcp::{
    McpServer, DEFAULT_PROTOCOL_VERSION, INVALID_PARAMS, INVALID_REQUEST, METHOD_NOT_FOUND,
    PARSE_ERROR, SERVER_NAME, SERVER_VERSION,
};
use cairn::store::Store;
use serde_json::{json, Value};

fn new_server() -> McpServer {
    McpServer::new(Store::open_in_memory().unwrap())
}

fn request(server: &mut McpServer, id: i64, method: &str, params: Value) -> Value {
    let message = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params
    });
    server
        .handle_message(message)
        .expect("a request must produce a response")
}

fn call_tool_raw(server: &mut McpServer, id: i64, name: &str, arguments: Value) -> Value {
    let response = request(
        server,
        id,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    );
    assert_eq!(response["jsonrpc"], "2.0");
    assert_eq!(response["id"], json!(id));
    assert!(
        response.get("error").is_none(),
        "unexpected JSON-RPC error: {response}"
    );
    response["result"].clone()
}

fn tool_json(server: &mut McpServer, id: i64, name: &str, arguments: Value) -> Value {
    let result = call_tool_raw(server, id, name, arguments);
    assert_eq!(
        result["isError"],
        json!(false),
        "tool returned an error: {result}"
    );
    let content = result["content"].as_array().expect("content array");
    assert_eq!(content.len(), 1);
    assert_eq!(content[0]["type"], "text");
    serde_json::from_str(content[0]["text"].as_str().expect("text content"))
        .expect("tool text must be valid JSON")
}

fn tool_error_text(result: &Value) -> String {
    assert_eq!(
        result["isError"],
        json!(true),
        "expected a tool error, got: {result}"
    );
    let content = result["content"].as_array().expect("content array");
    assert_eq!(content.len(), 1);
    assert_eq!(content[0]["type"], "text");
    content[0]["text"]
        .as_str()
        .expect("text content")
        .to_owned()
}

#[test]
fn initialize_reports_capabilities_and_protocol_version() {
    let mut server = new_server();

    let response = request(
        &mut server,
        1,
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "cairn-tests", "version": "0.1" }
        }),
    );
    assert_eq!(response["jsonrpc"], "2.0");
    assert_eq!(response["id"], json!(1));
    let result = &response["result"];
    assert_eq!(result["protocolVersion"], DEFAULT_PROTOCOL_VERSION);
    assert_eq!(result["capabilities"], json!({ "tools": {} }));
    assert_eq!(
        result["serverInfo"],
        json!({ "name": SERVER_NAME, "version": SERVER_VERSION })
    );
    assert_eq!(result["serverInfo"]["name"], "cairn");

    // The server echoes a non-empty protocol version requested by the client.
    let response = request(
        &mut server,
        2,
        "initialize",
        json!({ "protocolVersion": "2025-03-26" }),
    );
    assert_eq!(response["result"]["protocolVersion"], "2025-03-26");

    // Missing protocolVersion falls back to the default.
    let response = request(&mut server, 3, "initialize", json!({}));
    assert_eq!(
        response["result"]["protocolVersion"],
        DEFAULT_PROTOCOL_VERSION
    );
}

#[test]
fn initialized_notification_is_ignored() {
    let mut server = new_server();

    let notification = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    assert!(server.handle_message(notification).is_none());
    assert!(server
        .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
        .is_none());
    assert!(server.handle_line("").is_none());
    assert!(server.handle_line("   ").is_none());

    // The server keeps serving requests afterwards.
    let response = request(&mut server, 5, "ping", json!({}));
    assert_eq!(response["result"], json!({}));
}

#[test]
fn tools_list_exposes_expected_tools_and_schemas() {
    let mut server = new_server();
    let response = request(&mut server, 2, "tools/list", json!({}));
    let tools = response["result"]["tools"].as_array().expect("tools array");
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "cairn_remember",
            "cairn_recall",
            "cairn_list",
            "cairn_forget"
        ]
    );

    for tool in tools {
        assert!(tool["description"]
            .as_str()
            .is_some_and(|description| !description.is_empty()));
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], json!(false));
        assert!(schema["properties"].is_object());
        assert!(schema["required"].is_array());
    }

    let remember = &tools[0]["inputSchema"];
    assert_eq!(remember["required"], json!(["content"]));
    let props = remember["properties"].as_object().unwrap();
    let mut keys: Vec<&str> = props.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec!["content", "importance", "kind", "session_id", "tags"]
    );
    assert_eq!(props["content"]["type"], "string");
    assert_eq!(
        props["kind"]["enum"],
        json!(["note", "fact", "event", "preference"])
    );
    assert_eq!(props["importance"]["type"], "integer");
    assert_eq!(props["importance"]["minimum"], json!(1));
    assert_eq!(props["importance"]["maximum"], json!(5));
    assert_eq!(props["tags"]["type"], "array");
    assert_eq!(props["tags"]["items"]["type"], "string");
    assert_eq!(props["session_id"]["type"], "string");

    let recall = &tools[1]["inputSchema"];
    assert_eq!(recall["required"], json!(["query"]));
    let props = recall["properties"].as_object().unwrap();
    let mut keys: Vec<&str> = props.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["kind", "limit", "query"]);
    assert_eq!(props["query"]["type"], "string");
    assert_eq!(props["limit"]["type"], "integer");
    assert_eq!(props["limit"]["minimum"], json!(1));
    assert_eq!(props["limit"]["maximum"], json!(1000));
    assert_eq!(
        props["kind"]["enum"],
        json!(["note", "fact", "event", "preference"])
    );

    let list = &tools[2]["inputSchema"];
    assert_eq!(list["required"], json!([]));
    let props = list["properties"].as_object().unwrap();
    let mut keys: Vec<&str> = props.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, vec!["kind", "limit"]);

    let forget = &tools[3]["inputSchema"];
    assert_eq!(forget["required"], json!(["id"]));
    assert_eq!(forget["properties"]["id"]["type"], "integer");
    assert_eq!(forget["properties"]["id"]["minimum"], json!(1));
}

#[test]
fn remember_recall_list_forget_roundtrip() {
    let mut server = new_server();

    let stored = tool_json(
        &mut server,
        10,
        "cairn_remember",
        json!({
            "content": "Rust ownership prevents data races",
            "kind": "fact",
            "tags": ["rust", "ownership", "rust"],
            "importance": 5,
            "session_id": "session-1"
        }),
    );
    assert_eq!(stored["id"], json!(1));
    assert_eq!(stored["content"], "Rust ownership prevents data races");
    assert_eq!(stored["kind"], "fact");
    assert_eq!(stored["tags"], json!(["rust", "ownership"]));
    assert_eq!(stored["importance"], json!(5));
    assert_eq!(stored["session_id"], "session-1");
    assert_eq!(stored["deleted_at"], Value::Null);
    assert!(stored["created_at"].is_string());
    assert!(stored["updated_at"].is_string());

    let defaulted = tool_json(
        &mut server,
        11,
        "cairn_remember",
        json!({ "content": "Buy oat milk" }),
    );
    assert_eq!(defaulted["id"], json!(2));
    assert_eq!(defaulted["kind"], "note");
    assert_eq!(defaulted["tags"], json!([]));
    assert_eq!(defaulted["importance"], json!(3));
    assert_eq!(defaulted["session_id"], Value::Null);

    let recalled = tool_json(
        &mut server,
        12,
        "cairn_recall",
        json!({ "query": "ownership" }),
    );
    let hits = recalled.as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["id"], json!(1));
    assert_eq!(hits[0]["content"], "Rust ownership prevents data races");
    assert_eq!(hits[0]["kind"], "fact");
    assert!(hits[0]["score"].as_f64().unwrap() > 0.0);

    let none = tool_json(
        &mut server,
        13,
        "cairn_recall",
        json!({ "query": "ownership", "kind": "note" }),
    );
    assert_eq!(none, json!([]));

    let recalled = tool_json(
        &mut server,
        14,
        "cairn_recall",
        json!({ "query": "RUST", "limit": 1, "kind": "fact" }),
    );
    assert_eq!(recalled.as_array().unwrap().len(), 1);

    let listed = tool_json(&mut server, 15, "cairn_list", json!({}));
    let listed_ids: Vec<i64> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|memory| memory["id"].as_i64().unwrap())
        .collect();
    assert_eq!(listed_ids, vec![2, 1]);

    let listed = tool_json(&mut server, 16, "cairn_list", json!({ "limit": 1 }));
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["id"], json!(2));

    let listed = tool_json(&mut server, 17, "cairn_list", json!({ "kind": "fact" }));
    let listed_ids: Vec<i64> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|memory| memory["id"].as_i64().unwrap())
        .collect();
    assert_eq!(listed_ids, vec![1]);

    // Omitted `arguments` is equivalent to an empty object for tools with no required fields.
    let response = request(
        &mut server,
        18,
        "tools/call",
        json!({ "name": "cairn_list" }),
    );
    assert_eq!(response["result"]["isError"], json!(false));

    let forgotten = tool_json(&mut server, 19, "cairn_forget", json!({ "id": 1 }));
    assert_eq!(forgotten, json!({ "id": 1, "forgotten": true }));

    for (id, query) in [(20, "ownership"), (21, "rust")] {
        let recalled = tool_json(&mut server, id, "cairn_recall", json!({ "query": query }));
        assert_eq!(
            recalled,
            json!([]),
            "forgotten memory resurfaced for {query:?}"
        );
    }

    let listed = tool_json(&mut server, 22, "cairn_list", json!({}));
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["id"], json!(2));

    let second_forget = call_tool_raw(&mut server, 23, "cairn_forget", json!({ "id": 1 }));
    let error = tool_error_text(&second_forget);
    assert!(error.contains("not found"), "unexpected text: {error}");

    let missing = call_tool_raw(&mut server, 24, "cairn_forget", json!({ "id": 999 }));
    assert!(tool_error_text(&missing).contains("not found"));

    // The server stays healthy after tool-level errors.
    let pong = request(&mut server, 25, "ping", json!({}));
    assert_eq!(pong["result"], json!({}));
}

#[test]
fn invalid_tool_arguments_return_is_error_results() {
    let mut server = new_server();
    let _baseline = tool_json(
        &mut server,
        1,
        "cairn_remember",
        json!({ "content": "Baseline memory" }),
    );

    let invalid_remember = [
        json!({}),
        json!({ "content": "" }),
        json!({ "content": "   \n\t " }),
        json!({ "content": 42 }),
        json!({ "content": "x", "kind": "invalid" }),
        json!({ "content": "x", "kind": "Fact" }),
        json!({ "content": "x", "kind": 7 }),
        json!({ "content": "x", "importance": 0 }),
        json!({ "content": "x", "importance": 6 }),
        json!({ "content": "x", "importance": "3" }),
        json!({ "content": "x", "importance": 3.5 }),
        json!({ "content": "x", "tags": "rust" }),
        json!({ "content": "x", "tags": [1, 2] }),
        json!({ "content": "x", "tags": ["valid", "  "] }),
        json!({ "content": "x", "session_id": 12 }),
        json!({ "content": "x", "session_id": null }),
        json!({ "content": "x", "unknown": true }),
    ];
    for (index, arguments) in invalid_remember.into_iter().enumerate() {
        let result = call_tool_raw(
            &mut server,
            100 + index as i64,
            "cairn_remember",
            arguments.clone(),
        );
        let text = tool_error_text(&result);
        assert!(
            text.starts_with("Invalid arguments:"),
            "arguments {arguments}: {text}"
        );
    }

    let invalid_recall = [
        json!({}),
        json!({ "query": 5 }),
        json!({ "query": "x", "limit": 0 }),
        json!({ "query": "x", "limit": 1001 }),
        json!({ "query": "x", "limit": -1 }),
        json!({ "query": "x", "limit": "10" }),
        json!({ "query": "x", "limit": 1.5 }),
        json!({ "query": "x", "kind": "bogus" }),
        json!({ "query": "x", "kind": null }),
        json!({ "query": "x", "extra": 1 }),
    ];
    for (index, arguments) in invalid_recall.into_iter().enumerate() {
        let result = call_tool_raw(
            &mut server,
            200 + index as i64,
            "cairn_recall",
            arguments.clone(),
        );
        let text = tool_error_text(&result);
        assert!(
            text.starts_with("Invalid arguments:"),
            "arguments {arguments}: {text}"
        );
    }

    let invalid_list = [
        json!({ "limit": 0 }),
        json!({ "limit": 1001 }),
        json!({ "limit": "5" }),
        json!({ "kind": "bogus" }),
        json!({ "offset": 1 }),
    ];
    for (index, arguments) in invalid_list.into_iter().enumerate() {
        let result = call_tool_raw(
            &mut server,
            300 + index as i64,
            "cairn_list",
            arguments.clone(),
        );
        let text = tool_error_text(&result);
        assert!(
            text.starts_with("Invalid arguments:"),
            "arguments {arguments}: {text}"
        );
    }

    let invalid_forget = [
        json!({}),
        json!({ "id": "1" }),
        json!({ "id": 0 }),
        json!({ "id": -3 }),
        json!({ "id": 1.5 }),
        json!({ "id": 1, "force": true }),
    ];
    for (index, arguments) in invalid_forget.into_iter().enumerate() {
        let result = call_tool_raw(
            &mut server,
            400 + index as i64,
            "cairn_forget",
            arguments.clone(),
        );
        let text = tool_error_text(&result);
        assert!(
            text.starts_with("Invalid arguments:"),
            "arguments {arguments}: {text}"
        );
    }

    // No invalid call crashed the server or mutated the store.
    let listed = tool_json(&mut server, 500, "cairn_list", json!({}));
    assert_eq!(listed.as_array().unwrap().len(), 1);
    let pong = request(&mut server, 501, "ping", json!({}));
    assert_eq!(pong["result"], json!({}));
}

#[test]
fn protocol_errors_unknown_methods_and_parse_errors() {
    let mut server = new_server();

    let pong = request(&mut server, 1, "ping", json!({}));
    assert_eq!(pong, json!({ "jsonrpc": "2.0", "id": 1, "result": {} }));

    let unknown = request(&mut server, 2, "resources/list", json!({}));
    assert_eq!(unknown["jsonrpc"], "2.0");
    assert_eq!(unknown["id"], json!(2));
    assert!(unknown.get("result").is_none());
    assert_eq!(unknown["error"]["code"], json!(METHOD_NOT_FOUND));
    assert_eq!(unknown["error"]["code"], json!(-32601));
    assert!(unknown["error"]["message"]
        .as_str()
        .unwrap()
        .contains("resources/list"));

    // String request ids are preserved verbatim.
    let response = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": "req-abc",
            "method": "cairn/unknown"
        }))
        .unwrap();
    assert_eq!(response["id"], json!("req-abc"));
    assert_eq!(response["error"]["code"], json!(METHOD_NOT_FOUND));

    // Notifications never receive responses, including unknown notifications.
    assert!(server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled"
        }))
        .is_none());

    // Unknown tool names and malformed tools/call envelopes are invalid params.
    let response = request(
        &mut server,
        4,
        "tools/call",
        json!({ "name": "cairn_unknown", "arguments": {} }),
    );
    assert_eq!(response["error"]["code"], json!(INVALID_PARAMS));
    assert!(response.get("result").is_none());

    let malformed_params = [
        Value::Null,
        json!([]),
        json!({}),
        json!({ "name": 5 }),
        json!({ "name": "cairn_list", "arguments": [] }),
        json!({ "name": "cairn_remember", "arguments": "text" }),
    ];
    for params in malformed_params {
        let response = request(&mut server, 5, "tools/call", params.clone());
        assert_eq!(
            response["error"]["code"],
            json!(INVALID_PARAMS),
            "params: {params}"
        );
        assert!(response.get("result").is_none());
    }

    let response = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call"
        }))
        .unwrap();
    assert_eq!(response["error"]["code"], json!(INVALID_PARAMS));

    // Invalid JSON on a line yields a parse error and does not stop the server.
    let line = server
        .handle_line("{not json")
        .expect("parse error response");
    let parsed: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(parsed["jsonrpc"], "2.0");
    assert_eq!(parsed["id"], Value::Null);
    assert_eq!(parsed["error"]["code"], json!(PARSE_ERROR));
    assert_eq!(parsed["error"]["code"], json!(-32700));
    assert!(parsed.get("result").is_none());

    let invalid_requests = [
        json!({ "jsonrpc": "2.0", "id": 7 }),
        json!({ "jsonrpc": "1.0", "id": 8, "method": "ping" }),
        json!({ "jsonrpc": "2.0", "id": 9, "method": 123 }),
        json!([]),
        json!("hello"),
    ];
    for message in invalid_requests {
        let response = server
            .handle_message(message.clone())
            .expect("invalid request must produce an error response");
        assert_eq!(
            response["error"]["code"],
            json!(INVALID_REQUEST),
            "message: {message}"
        );
        assert_eq!(response["jsonrpc"], "2.0");
        assert!(response.get("result").is_none());
    }

    let response = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": { "bad": true },
            "method": "ping"
        }))
        .unwrap();
    assert_eq!(response["error"]["code"], json!(INVALID_REQUEST));
    assert_eq!(response["id"], Value::Null);

    let response = server
        .handle_message(json!({ "jsonrpc": "2.0", "id": 10 }))
        .unwrap();
    assert_eq!(response["error"]["code"], json!(INVALID_REQUEST));
    assert_eq!(response["id"], json!(10));

    // Still alive after all protocol errors.
    let pong = request(&mut server, 11, "ping", json!({}));
    assert_eq!(pong["result"], json!({}));
}

#[test]
fn stdio_serves_newline_delimited_json_rpc_only() {
    let mut server = new_server();
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"cairn_remember","arguments":{"content":"Stdio memory about ferries"}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"cairn_recall","arguments":{"query":"ferries"}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"ping"}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"missing/method"}"#,
        "",
    ]
    .join("\n");

    let mut output = Vec::new();
    server.serve(input.as_bytes(), &mut output).unwrap();

    let text = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        5,
        "notifications and blank lines must not produce responses: {text}"
    );
    let responses: Vec<Value> = lines
        .iter()
        .map(|line| serde_json::from_str(line).expect("each stdout line must be JSON"))
        .collect();
    let ids: Vec<i64> = responses
        .iter()
        .map(|response| response["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, vec![1, 2, 3, 4, 5]);

    assert_eq!(responses[0]["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "cairn");

    let stored: Value = serde_json::from_str(
        responses[1]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(stored["id"], json!(1));
    assert_eq!(stored["content"], "Stdio memory about ferries");

    let recalled: Value = serde_json::from_str(
        responses[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(recalled.as_array().unwrap().len(), 1);
    assert_eq!(recalled[0]["content"], "Stdio memory about ferries");
    assert!(recalled[0]["score"].as_f64().unwrap() > 0.0);

    assert_eq!(responses[3]["result"], json!({}));
    assert_eq!(responses[4]["error"]["code"], json!(METHOD_NOT_FOUND));
    assert!(!text.contains("notifications/initialized"));
}
