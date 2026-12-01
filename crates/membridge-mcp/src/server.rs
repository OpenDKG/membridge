//! MCP JSON-RPC dispatch with exactly five memory tools.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::client::{ClientError, DaemonClient};

const LATEST_PROTOCOL: &str = "2025-11-25";
const SUPPORTED_PROTOCOLS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// MCP server over one daemon client.
pub struct McpServer<C> {
    client: C,
}

impl<C: DaemonClient> McpServer<C> {
    pub fn new(client: C) -> Self {
        Self { client }
    }

    /// Handle one newline-delimited JSON-RPC message.
    ///
    /// Returns `None` for notifications and empty lines.
    pub fn handle_line(&self, line: &str) -> Option<Value> {
        if line.trim().is_empty() {
            return None;
        }
        let request: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(_) => return Some(rpc_error(Value::Null, -32700, "Parse error")),
        };
        self.handle_request(request)
    }

    fn handle_request(&self, request: Value) -> Option<Value> {
        let Some(object) = request.as_object() else {
            return Some(rpc_error(Value::Null, -32600, "Invalid Request"));
        };

        let id = object.get("id").cloned();
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return id.map(|id| rpc_error(id, -32600, "jsonrpc must be \"2.0\""));
        }
        let Some(method) = object.get("method").and_then(Value::as_str) else {
            return id.map(|id| rpc_error(id, -32600, "method is required"));
        };

        // Notifications have no id and never receive a response.
        let id = id?;

        let result = match method {
            "initialize" => Ok(self.initialize(object.get("params"))),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools()})),
            "tools/call" => self.tools_call(object.get("params")),
            _ => Err((-32601, format!("unknown method {method}"))),
        };

        Some(match result {
            Ok(value) => json!({"jsonrpc": "2.0", "id": id, "result": value}),
            Err((code, message)) => rpc_error(id, code, &message),
        })
    }

    fn initialize(&self, params: Option<&Value>) -> Value {
        let requested = params
            .and_then(|params| params.get("protocolVersion"))
            .and_then(Value::as_str);
        let protocol = requested
            .filter(|version| SUPPORTED_PROTOCOLS.contains(version))
            .unwrap_or(LATEST_PROTOCOL);

        json!({
            "protocolVersion": protocol,
            "capabilities": {
                "tools": {"listChanged": false}
            },
            "serverInfo": {
                "name": "membridge-mcp",
                "version": env!("CARGO_PKG_VERSION")
            },
            "instructions": "Local-first encrypted memory. remember and find work offline. share and publish enqueue durable jobs and may be blocked until a funded DKG node exists."
        })
    }

    fn tools_call(&self, params: Option<&Value>) -> Result<Value, (i32, String)> {
        let params = params.ok_or((-32602, "params are required".to_owned()))?;
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or((-32602, "params.name is required".to_owned()))?;
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !arguments.is_object() {
            return Err((-32602, "params.arguments must be an object".to_owned()));
        }

        Ok(self.call_tool(name, &arguments))
    }

    fn call_tool(&self, name: &str, arguments: &Value) -> Value {
        let outcome = match name {
            "memory_remember" => serde_json::from_value::<RememberArgs>(arguments.clone())
                .map_err(arguments_error)
                .and_then(|input| {
                    self.client
                        .call("POST", "/v1/remember", Some(&input.into_body()))
                }),
            "memory_find" => serde_json::from_value::<FindArgs>(arguments.clone())
                .map_err(arguments_error)
                .and_then(|input| {
                    self.client
                        .call("POST", "/v1/find", Some(&input.into_body()))
                }),
            "memory_share" => serde_json::from_value::<ShareArgs>(arguments.clone())
                .map_err(arguments_error)
                .and_then(|input| {
                    self.client
                        .call("POST", "/v1/share", Some(&input.into_body()))
                }),
            "memory_publish" => serde_json::from_value::<PublishArgs>(arguments.clone())
                .map_err(arguments_error)
                .and_then(|input| {
                    self.client
                        .call("POST", "/v1/publish", Some(&input.into_body()))
                }),
            "memory_job" => serde_json::from_value::<JobArgs>(arguments.clone())
                .map_err(arguments_error)
                .and_then(|input| {
                    self.client
                        .call("GET", &format!("/v1/jobs/{}", input.job_id), None)
                }),
            _ => Err(ClientError {
                status: 0,
                code: "UNKNOWN_TOOL".to_owned(),
                message: format!("unknown tool {name}"),
            }),
        };

        match outcome {
            Ok(value) => tool_text(value),
            Err(error) => tool_error(error),
        }
    }
}

fn tool_text(value: Value) -> Value {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_owned());
    json!({
        "content": [{"type": "text", "text": text}],
        "isError": false
    })
}

fn tool_error(error: ClientError) -> Value {
    let text = serde_json::to_string_pretty(&json!({
        "error": {
            "code": error.code,
            "message": error.message,
            "status": error.status
        }
    }))
    .unwrap_or_else(|_| "{\"error\":{\"code\":\"INTERNAL\"}}".to_owned());
    json!({
        "content": [{"type": "text", "text": text}],
        "isError": true
    })
}

fn arguments_error(error: serde_json::Error) -> ClientError {
    ClientError {
        status: 0,
        code: "INVALID_ARGUMENTS".to_owned(),
        message: error.to_string(),
    }
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": code, "message": message}
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RememberArgs {
    namespace: String,
    #[serde(rename = "type")]
    memory_type: String,
    title: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    visibility: Option<String>,
    data: Value,
}

impl RememberArgs {
    fn into_body(self) -> Value {
        let mut body = Map::new();
        body.insert("namespace".to_owned(), Value::String(self.namespace));
        body.insert("type".to_owned(), Value::String(self.memory_type));
        body.insert("title".to_owned(), Value::String(self.title));
        body.insert("tags".to_owned(), json!(self.tags));
        body.insert("data".to_owned(), self.data);
        if let Some(visibility) = self.visibility {
            body.insert("visibility".to_owned(), Value::String(visibility));
        }
        Value::Object(body)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FindArgs {
    #[serde(default)]
    namespace: Option<String>,
    #[serde(rename = "type", default)]
    memory_type: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    include_snapshots: Option<bool>,
    #[serde(default)]
    limit: Option<u32>,
}

impl FindArgs {
    fn into_body(self) -> Value {
        let mut body = Map::new();
        body.insert("tags".to_owned(), json!(self.tags));
        insert_optional(&mut body, "namespace", self.namespace);
        insert_optional(&mut body, "type", self.memory_type);
        insert_optional(&mut body, "text", self.text);
        insert_optional(&mut body, "includeSnapshots", self.include_snapshots);
        insert_optional(&mut body, "limit", self.limit);
        Value::Object(body)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ShareArgs {
    memory_id: String,
    context_graph_id: String,
    #[serde(default)]
    expected_access_policy: Option<String>,
}

impl ShareArgs {
    fn into_body(self) -> Value {
        let mut body = Map::new();
        body.insert("memoryId".to_owned(), Value::String(self.memory_id));
        body.insert(
            "contextGraphId".to_owned(),
            Value::String(self.context_graph_id),
        );
        insert_optional(
            &mut body,
            "expectedAccessPolicy",
            self.expected_access_policy,
        );
        Value::Object(body)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublishArgs {
    memory_id: String,
    context_graph_id: String,
    #[serde(default)]
    expected_access_policy: Option<String>,
    #[serde(default)]
    options: Option<PublishOptions>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublishOptions {
    #[serde(default)]
    publish_epochs: Option<i64>,
}

impl PublishArgs {
    fn into_body(self) -> Value {
        let mut body = Map::new();
        body.insert("memoryId".to_owned(), Value::String(self.memory_id));
        body.insert(
            "contextGraphId".to_owned(),
            Value::String(self.context_graph_id),
        );
        insert_optional(
            &mut body,
            "expectedAccessPolicy",
            self.expected_access_policy,
        );
        if let Some(options) = self.options {
            let mut option_body = Map::new();
            insert_optional(&mut option_body, "publishEpochs", options.publish_epochs);
            body.insert("options".to_owned(), Value::Object(option_body));
        }
        Value::Object(body)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JobArgs {
    job_id: String,
}

fn insert_optional<T: serde::Serialize>(
    body: &mut Map<String, Value>,
    key: &str,
    value: Option<T>,
) {
    if let Some(value) = value
        && let Ok(value) = serde_json::to_value(value)
    {
        body.insert(key.to_owned(), value);
    }
}

fn tools() -> Value {
    json!([
        {
            "name": "memory_remember",
            "description": "Write a local encrypted memory. Only local visibility is accepted; share/publish change the tier later.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "namespace": {"type": "string"},
                    "type": {"type": "string"},
                    "title": {"type": "string"},
                    "tags": {"type": "array", "items": {"type": "string"}},
                    "visibility": {"type": "string", "enum": ["local", "shared", "published"]},
                    "data": {"type": "object", "additionalProperties": true}
                },
                "required": ["namespace", "type", "title", "data"],
                "additionalProperties": false
            }
        },
        {
            "name": "memory_find",
            "description": "Search local encrypted memories with escaped FTS5 text, exact tags and optional filters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "namespace": {"type": "string"},
                    "type": {"type": "string"},
                    "tags": {"type": "array", "items": {"type": "string"}},
                    "text": {"type": "string"},
                    "includeSnapshots": {"type": "boolean"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 100}
                },
                "additionalProperties": false
            }
        },
        {
            "name": "memory_share",
            "description": "Enqueue an explicit WM to SWM share. Returns a durable job; blocked without a usable node.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "memoryId": {"type": "string"},
                    "contextGraphId": {"type": "string", "description": "Bare context graph ID, not a DID URI."},
                    "expectedAccessPolicy": {"type": "string", "enum": ["private", "public"]}
                },
                "required": ["memoryId", "contextGraphId"],
                "additionalProperties": false
            }
        },
        {
            "name": "memory_publish",
            "description": "Enqueue an explicit SWM to VM publish. Always async; never reports success without a real UAL.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "memoryId": {"type": "string"},
                    "contextGraphId": {"type": "string", "description": "Bare context graph ID, not a DID URI."},
                    "expectedAccessPolicy": {"type": "string", "enum": ["private", "public"]},
                    "options": {
                        "type": "object",
                        "properties": {
                            "publishEpochs": {"type": "integer", "minimum": 1, "maximum": 1000}
                        },
                        "additionalProperties": false
                    }
                },
                "required": ["memoryId", "contextGraphId"],
                "additionalProperties": false
            }
        },
        {
            "name": "memory_job",
            "description": "Read the durable state of a share or publish job.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "jobId": {"type": "string"}
                },
                "required": ["jobId"],
                "additionalProperties": false
            }
        }
    ])
}

/// Wrap a shared client so tests and callers can keep a handle.
impl<T: DaemonClient + ?Sized> DaemonClient for Arc<T> {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, ClientError> {
        (**self).call(method, path, body)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::McpServer;
    use crate::client::{ClientError, DaemonClient};

    struct MockClient;

    impl DaemonClient for MockClient {
        fn call(
            &self,
            method: &str,
            path: &str,
            body: Option<&Value>,
        ) -> Result<Value, ClientError> {
            match path {
                "/v1/remember" => {
                    let body = body.unwrap();
                    assert_eq!(body["namespace"], "axiom-workspace");
                    assert_eq!(body["type"], "finding");
                    Ok(json!({"id": "mb_test", "visibility": "local"}))
                }
                "/v1/find" => {
                    let body = body.unwrap();
                    assert_eq!(body["text"], "tool");
                    assert_eq!(body["limit"], 5);
                    Ok(json!({"items": [], "rulesStatus": "stale", "total": 0}))
                }
                "/v1/share" => {
                    let body = body.unwrap();
                    assert_eq!(body["memoryId"], "mb_test");
                    assert_eq!(body["contextGraphId"], "axiom-team");
                    Ok(json!({"jobId": "job_test", "status": "blocked"}))
                }
                "/v1/publish" => {
                    let body = body.unwrap();
                    assert_eq!(body["options"]["publishEpochs"], 2);
                    Ok(json!({"jobId": "job_pub", "status": "blocked"}))
                }
                "/v1/jobs/job_test" => {
                    assert_eq!(method, "GET");
                    Ok(json!({"jobId": "job_test", "status": "blocked"}))
                }
                "/v1/jobs/missing" => Err(ClientError {
                    status: 404,
                    code: "JOB_NOT_FOUND".to_owned(),
                    message: "no job exists with this id".to_owned(),
                }),
                other => panic!("unexpected path {other}"),
            }
        }
    }

    fn server() -> McpServer<Arc<MockClient>> {
        McpServer::new(Arc::new(MockClient))
    }

    fn call(server: &McpServer<Arc<MockClient>>, message: Value) -> Value {
        server
            .handle_line(&message.to_string())
            .expect("request must produce a response")
    }

    #[test]
    fn initialize_reports_tools_capability() {
        let response = call(
            &server(),
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}),
        );
        assert_eq!(response["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(response["result"]["serverInfo"]["name"], "membridge-mcp");
        assert!(response["result"]["capabilities"]["tools"].is_object());
    }

    #[test]
    fn lists_exactly_five_tools() {
        let response = call(
            &server(),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        );
        let tools = response["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "memory_remember",
                "memory_find",
                "memory_share",
                "memory_publish",
                "memory_job"
            ]
        );
        for tool in tools {
            assert_eq!(tool["inputSchema"]["type"], "object");
        }
    }

    #[test]
    fn routes_each_tool_to_the_daemon_contract() {
        let server = server();

        let remembered = call(
            &server,
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {
                    "name": "memory_remember",
                    "arguments": {
                        "namespace": "axiom-workspace",
                        "type": "finding",
                        "title": "Finding",
                        "tags": ["security"],
                        "data": {"rule": "BB-042"}
                    }
                }
            }),
        );
        assert_eq!(remembered["result"]["isError"], false);
        assert!(
            remembered["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("mb_test")
        );

        let found = call(
            &server,
            json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {"name": "memory_find", "arguments": {"text": "tool", "limit": 5}}
            }),
        );
        assert_eq!(found["result"]["isError"], false);
        assert!(
            found["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("rulesStatus")
        );

        let shared = call(
            &server,
            json!({
                "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": {
                    "name": "memory_share",
                    "arguments": {"memoryId": "mb_test", "contextGraphId": "axiom-team"}
                }
            }),
        );
        assert_eq!(shared["result"]["isError"], false);

        let published = call(
            &server,
            json!({
                "jsonrpc": "2.0", "id": 6, "method": "tools/call",
                "params": {
                    "name": "memory_publish",
                    "arguments": {
                        "memoryId": "mb_test",
                        "contextGraphId": "axiom-team",
                        "options": {"publishEpochs": 2}
                    }
                }
            }),
        );
        assert_eq!(published["result"]["isError"], false);

        let job = call(
            &server,
            json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": {"name": "memory_job", "arguments": {"jobId": "job_test"}}
            }),
        );
        assert_eq!(job["result"]["isError"], false);
        assert!(
            job["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("job_test")
        );
    }

    #[test]
    fn daemon_errors_are_tool_errors_not_false_successes() {
        let response = call(
            &server(),
            json!({
                "jsonrpc": "2.0", "id": 8, "method": "tools/call",
                "params": {"name": "memory_job", "arguments": {"jobId": "missing"}}
            }),
        );
        assert_eq!(response["result"]["isError"], true);
        assert!(
            response["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("JOB_NOT_FOUND")
        );
    }

    #[test]
    fn unknown_tool_and_bad_arguments_are_structured_errors() {
        let server = server();
        let unknown = call(
            &server,
            json!({
                "jsonrpc": "2.0", "id": 9, "method": "tools/call",
                "params": {"name": "memory_delete", "arguments": {}}
            }),
        );
        assert_eq!(unknown["result"]["isError"], true);
        assert!(
            unknown["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("UNKNOWN_TOOL")
        );

        let invalid = call(
            &server,
            json!({
                "jsonrpc": "2.0", "id": 10, "method": "tools/call",
                "params": {"name": "memory_remember", "arguments": {"namespace": "x"}}
            }),
        );
        assert_eq!(invalid["result"]["isError"], true);
        assert!(
            invalid["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("INVALID_ARGUMENTS")
        );
    }

    #[test]
    fn notifications_get_no_response_and_bad_json_is_an_error() {
        let server = server();
        assert!(
            server
                .handle_line(
                    &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string()
                )
                .is_none()
        );

        let parse_error = server.handle_line("{").unwrap();
        assert_eq!(parse_error["error"]["code"], -32700);

        let missing = call(
            &server,
            json!({"jsonrpc": "2.0", "id": 11, "method": "unknown/method"}),
        );
        assert_eq!(missing["error"]["code"], -32601);
    }
}
