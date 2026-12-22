// Copyright (C) 2026 Cairn contributors.
// SPDX-License-Identifier: AGPL-3.0-only

//! Minimal MCP server over newline-delimited JSON-RPC 2.0 on stdio.
//!
//! Only `stdout` carries protocol messages. Diagnostics go to `stderr` from the
//! CLI launcher, never from this module.

use std::io::{self, BufRead, Write};

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::model::{MemoryKind, NewMemory, DEFAULT_IMPORTANCE};
use crate::store::{Store, StoreError};

pub const SERVER_NAME: &str = "cairn";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;

const DEFAULT_RECALL_LIMIT: usize = 10;
const DEFAULT_LIST_LIMIT: usize = 50;
const MAX_TOOL_LIMIT: usize = 1000;

const KINDS: [&str; 4] = ["note", "fact", "event", "preference"];

/// A JSON-RPC error produced while dispatching a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(METHOD_NOT_FOUND, format!("Method not found: {method}"))
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }
}

/// MCP request handler bound to a single [`Store`].
pub struct McpServer {
    store: Store,
}

impl McpServer {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    /// Read newline-delimited JSON-RPC messages until EOF, writing one compact
    /// JSON response line for every request that needs a response.
    pub fn serve<R: BufRead, W: Write>(&mut self, mut reader: R, mut writer: W) -> io::Result<()> {
        let mut buffer = Vec::new();

        loop {
            buffer.clear();
            let bytes_read = reader.read_until(b'\n', &mut buffer)?;
            if bytes_read == 0 {
                break;
            }

            let line = String::from_utf8_lossy(&buffer);
            if let Some(response) = self.handle_line(&line) {
                writer.write_all(response.as_bytes())?;
                writer.write_all(b"\n")?;
                writer.flush()?;
            }
        }

        writer.flush()
    }

    /// Handle one raw line. Returns `None` for blank lines and notifications.
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }

        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(error) => {
                return Some(
                    error_response(Value::Null, PARSE_ERROR, format!("Parse error: {error}"))
                        .to_string(),
                );
            }
        };

        self.handle_message(message)
            .map(|response| response.to_string())
    }

    /// Handle one parsed JSON-RPC message. Returns `None` for notifications,
    /// which by JSON-RPC 2.0 never receive a response.
    pub fn handle_message(&mut self, message: Value) -> Option<Value> {
        let Value::Object(object) = message else {
            return Some(error_response(
                Value::Null,
                INVALID_REQUEST,
                "Invalid Request: expected a JSON object",
            ));
        };

        let raw_id = object.get("id").cloned();
        if let Some(id) = &raw_id {
            if !id.is_string() && !id.is_number() && !id.is_null() {
                return Some(error_response(
                    Value::Null,
                    INVALID_REQUEST,
                    "Invalid Request: 'id' must be a string, number, or null",
                ));
            }
        }

        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(error_response(
                raw_id.unwrap_or(Value::Null),
                INVALID_REQUEST,
                "Invalid Request: 'jsonrpc' must be \"2.0\"",
            ));
        }

        let Some(method) = object.get("method").and_then(Value::as_str) else {
            return Some(error_response(
                raw_id.unwrap_or(Value::Null),
                INVALID_REQUEST,
                "Invalid Request: 'method' must be a string",
            ));
        };

        // Notifications (no "id") never receive a response. In particular,
        // `notifications/initialized` and any other notification are ignored.
        raw_id.as_ref()?;

        let id = raw_id.unwrap_or(Value::Null);
        let params = object.get("params");

        Some(match self.dispatch(method, params) {
            Ok(result) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result
            }),
            Err(error) => error_response(id, error.code, error.message),
        })
    }

    fn dispatch(&mut self, method: &str, params: Option<&Value>) -> Result<Value, RpcError> {
        match method {
            "initialize" => Ok(self.initialize(params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tool_definitions() })),
            "tools/call" => self.call_tool(params),
            other => Err(RpcError::method_not_found(other)),
        }
    }

    fn initialize(&self, params: Option<&Value>) -> Value {
        let protocol_version = params
            .and_then(|params| params.get("protocolVersion"))
            .and_then(Value::as_str)
            .filter(|version| !version.is_empty())
            .unwrap_or(DEFAULT_PROTOCOL_VERSION);

        json!({
            "protocolVersion": protocol_version,
            "capabilities": { "tools": {} },
            "serverInfo": {
                "name": SERVER_NAME,
                "version": SERVER_VERSION
            }
        })
    }

    fn call_tool(&mut self, params: Option<&Value>) -> Result<Value, RpcError> {
        let params = params
            .and_then(Value::as_object)
            .ok_or_else(|| RpcError::invalid_params("Invalid params: expected an object"))?;

        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("Invalid params: 'name' must be a string"))?;

        let empty = Map::new();
        let arguments = match params.get("arguments") {
            None => &empty,
            Some(Value::Object(arguments)) => arguments,
            Some(_) => {
                return Err(RpcError::invalid_params(
                    "Invalid params: 'arguments' must be an object",
                ));
            }
        };

        match name {
            "cairn_remember" => Ok(self.tool_remember(arguments)),
            "cairn_recall" => Ok(self.tool_recall(arguments)),
            "cairn_list" => Ok(self.tool_list(arguments)),
            "cairn_forget" => Ok(self.tool_forget(arguments)),
            other => Err(RpcError::invalid_params(format!(
                "Invalid params: unknown tool '{other}'"
            ))),
        }
    }

    fn tool_remember(&mut self, args: &Map<String, Value>) -> Value {
        let outcome = remember_arguments(args)
            .map_err(invalid)
            .and_then(|memory| self.store.add(memory).map_err(format_store_error));

        match outcome {
            Ok(memory) => tool_success(&memory),
            Err(message) => tool_error(message),
        }
    }

    fn tool_recall(&mut self, args: &Map<String, Value>) -> Value {
        let outcome = (|| -> Result<Value, String> {
            reject_unknown(args, &["query", "limit", "kind"]).map_err(invalid)?;
            let query = required_string(args, "query").map_err(invalid)?;
            let limit = optional_limit(args, DEFAULT_RECALL_LIMIT).map_err(invalid)?;
            let kind = optional_kind(args).map_err(invalid)?;

            let hits = self
                .store
                .search(query, limit, kind)
                .map_err(format_store_error)?;
            Ok(tool_success(&hits))
        })();

        outcome.unwrap_or_else(tool_error)
    }

    fn tool_list(&mut self, args: &Map<String, Value>) -> Value {
        let outcome = (|| -> Result<Value, String> {
            reject_unknown(args, &["limit", "kind"]).map_err(invalid)?;
            let limit = optional_limit(args, DEFAULT_LIST_LIMIT).map_err(invalid)?;
            let kind = optional_kind(args).map_err(invalid)?;

            let memories = self.store.list(limit, kind).map_err(format_store_error)?;
            Ok(tool_success(&memories))
        })();

        outcome.unwrap_or_else(tool_error)
    }

    fn tool_forget(&mut self, args: &Map<String, Value>) -> Value {
        let outcome = (|| -> Result<Value, String> {
            reject_unknown(args, &["id"]).map_err(invalid)?;
            let id = required_id(args).map_err(invalid)?;

            match self.store.forget(id).map_err(format_store_error)? {
                true => Ok(tool_success(&json!({ "id": id, "forgotten": true }))),
                false => Err(format!(
                    "Memory #{id} was not found or has already been forgotten."
                )),
            }
        })();

        outcome.unwrap_or_else(tool_error)
    }
}

fn remember_arguments(args: &Map<String, Value>) -> Result<NewMemory, String> {
    reject_unknown(
        args,
        &["content", "kind", "tags", "importance", "session_id"],
    )?;

    let content = required_string(args, "content")?;
    if content.trim().is_empty() {
        return Err("'content' must not be empty".to_owned());
    }

    let kind = optional_kind(args)?.unwrap_or(MemoryKind::Note);
    let tags = optional_tags(args)?;
    let importance = optional_importance(args)?;
    let session_id = optional_string(args, "session_id")?.map(str::to_owned);

    Ok(NewMemory {
        content: content.to_owned(),
        kind,
        tags,
        importance,
        session_id,
    })
}

fn reject_unknown(args: &Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    for key in args.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown argument '{key}'"));
        }
    }
    Ok(())
}

fn required_string<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    match args.get(key) {
        None => Err(format!("missing required field '{key}'")),
        Some(Value::String(value)) => Ok(value.as_str()),
        Some(_) => Err(format!("'{key}' must be a string")),
    }
}

fn optional_string<'a>(args: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(format!("'{key}' must be a string")),
    }
}

fn optional_kind(args: &Map<String, Value>) -> Result<Option<MemoryKind>, String> {
    match args.get("kind") {
        None => Ok(None),
        Some(Value::String(value)) => value
            .parse::<MemoryKind>()
            .map(Some)
            .map_err(|_| "'kind' must be one of: note, fact, event, preference".to_owned()),
        Some(_) => {
            Err("'kind' must be a string (one of: note, fact, event, preference)".to_owned())
        }
    }
}

fn optional_tags(args: &Map<String, Value>) -> Result<Vec<String>, String> {
    match args.get("tags") {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut tags = Vec::with_capacity(items.len());
            for item in items {
                let Value::String(tag) = item else {
                    return Err("'tags' must be an array of strings".to_owned());
                };
                if tag.trim().is_empty() {
                    return Err("'tags' must not contain empty strings".to_owned());
                }
                tags.push(tag.clone());
            }
            Ok(tags)
        }
        Some(_) => Err("'tags' must be an array of strings".to_owned()),
    }
}

fn optional_importance(args: &Map<String, Value>) -> Result<u8, String> {
    match args.get("importance") {
        None => Ok(DEFAULT_IMPORTANCE),
        Some(value) => {
            let Some(number) = value.as_i64() else {
                return Err("'importance' must be an integer between 1 and 5".to_owned());
            };
            if (1..=5).contains(&number) {
                Ok(number as u8)
            } else {
                Err(format!(
                    "'importance' must be an integer between 1 and 5 (got {number})"
                ))
            }
        }
    }
}

fn optional_limit(args: &Map<String, Value>, default: usize) -> Result<usize, String> {
    match args.get("limit") {
        None => Ok(default),
        Some(value) => {
            let Some(number) = value.as_i64() else {
                return Err(format!(
                    "'limit' must be an integer between 1 and {MAX_TOOL_LIMIT}"
                ));
            };
            if (1..=MAX_TOOL_LIMIT as i64).contains(&number) {
                usize::try_from(number).map_err(|_| "invalid 'limit'".to_owned())
            } else {
                Err(format!(
                    "'limit' must be an integer between 1 and {MAX_TOOL_LIMIT} (got {number})"
                ))
            }
        }
    }
}

fn required_id(args: &Map<String, Value>) -> Result<i64, String> {
    match args.get("id") {
        None => Err("missing required field 'id'".to_owned()),
        Some(value) => {
            let Some(id) = value.as_i64() else {
                return Err("'id' must be an integer >= 1".to_owned());
            };
            if id < 1 {
                return Err(format!("'id' must be an integer >= 1 (got {id})"));
            }
            Ok(id)
        }
    }
}

fn invalid(message: impl Into<String>) -> String {
    format!("Invalid arguments: {}", message.into())
}

fn format_store_error(error: StoreError) -> String {
    match error {
        StoreError::Validation(inner) => invalid(inner.to_string()),
        other => format!("Storage error: {other}"),
    }
}

fn tool_success<T: Serialize + ?Sized>(value: &T) -> Value {
    match serde_json::to_string_pretty(value) {
        Ok(text) => json!({
            "content": [{ "type": "text", "text": text }],
            "isError": false
        }),
        Err(error) => tool_error(format!("Failed to serialize tool result: {error}")),
    }
}

fn tool_error(message: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": message.into() }],
        "isError": true
    })
}

fn error_response(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}

fn tool_definitions() -> Vec<Value> {
    let kinds = KINDS;

    vec![
        json!({
            "name": "cairn_remember",
            "description": "Store a durable memory in the local Cairn database. Returns the stored record, including its id, as JSON text.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "content": {
                        "type": "string",
                        "description": "Text to remember. Must not be blank."
                    },
                    "kind": {
                        "type": "string",
                        "enum": kinds,
                        "default": "note",
                        "description": "Memory category."
                    },
                    "tags": {
                        "type": "array",
                        "items": { "type": "string" },
                        "default": [],
                        "description": "Optional labels. Values are trimmed and de-duplicated in order."
                    },
                    "importance": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 5,
                        "default": 3,
                        "description": "Importance from 1 (low) to 5 (high)."
                    },
                    "session_id": {
                        "type": "string",
                        "description": "Optional caller-defined session identifier."
                    }
                },
                "required": ["content"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "cairn_recall",
            "description": "Search active memories using deterministic lexical search (SQLite FTS5/BM25, with a LIKE fallback). Returns a JSON array of memories, each with a 'score' field where higher is better. An empty query returns the most recent active memories.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Search query. Whitespace-separated terms are combined with AND."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_TOOL_LIMIT,
                        "default": DEFAULT_RECALL_LIMIT,
                        "description": "Maximum number of results to return."
                    },
                    "kind": {
                        "type": "string",
                        "enum": kinds,
                        "description": "Optional category filter."
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "cairn_list",
            "description": "List the most recent active memories, newest first, as a JSON array.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_TOOL_LIMIT,
                        "default": DEFAULT_LIST_LIMIT,
                        "description": "Maximum number of memories to return."
                    },
                    "kind": {
                        "type": "string",
                        "enum": kinds,
                        "description": "Optional category filter."
                    }
                },
                "required": [],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "cairn_forget",
            "description": "Soft-delete one memory by id. Forgotten memories disappear from search, list, and export.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Id of the memory to forget."
                    }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
    ]
}
