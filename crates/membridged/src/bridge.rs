//! DKG V10 bridge used by the outbox worker.
//!
//! Routes and payloads follow the verified Gate 0.1 contract. The bridge never
//! invents a UAL; it reports only what the node returned.

use serde_json::{Value, json};

use crate::node::{self, NodeConfig, NodeResponse, Readiness};

/// Failure from one bridge operation.
#[derive(Debug, Clone)]
pub struct BridgeError {
    pub status: u16,
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

impl BridgeError {
    fn transport(message: impl Into<String>) -> Self {
        Self {
            status: 0,
            code: "NODE_TRANSPORT".to_owned(),
            message: message.into(),
            retryable: true,
        }
    }

    fn from_response(response: &NodeResponse) -> Self {
        let code = response
            .body
            .get("error")
            .and_then(|error| error.get("code"))
            .and_then(Value::as_str)
            .or_else(|| response.body.get("code").and_then(Value::as_str))
            .or_else(|| response.body.get("type").and_then(Value::as_str))
            .unwrap_or("NODE_ERROR")
            .to_owned();
        let message = response
            .body
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .or_else(|| response.body.get("error").and_then(Value::as_str))
            .or_else(|| response.body.get("message").and_then(Value::as_str))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("DKG node returned HTTP {}", response.status));

        Self {
            status: response.status,
            code,
            message,
            retryable: response.status >= 500 || response.status == 429,
        }
    }
}

/// Successful publish evidence.
#[derive(Debug, Clone)]
pub struct PublishOutcome {
    pub ual: String,
    pub tx_hash: Option<String>,
    pub ka_id: Option<String>,
}

/// The node operations needed by the outbox state machine.
pub trait NodeBridge: Send + Sync {
    fn readiness(&self) -> Readiness;
    fn context_graph_policy(&self, context_graph_id: &str) -> Result<Option<String>, BridgeError>;
    fn create_asset(&self, context_graph_id: &str, name: &str) -> Result<(), BridgeError>;
    fn write_quads(
        &self,
        context_graph_id: &str,
        name: &str,
        quads: &[Value],
    ) -> Result<(), BridgeError>;
    fn finalize(&self, context_graph_id: &str, name: &str) -> Result<(), BridgeError>;
    fn share(&self, context_graph_id: &str, name: &str) -> Result<(), BridgeError>;
    fn publish(
        &self,
        context_graph_id: &str,
        name: &str,
        publish_epochs: Option<i64>,
    ) -> Result<PublishOutcome, BridgeError>;
    fn history_ual(
        &self,
        context_graph_id: &str,
        name: &str,
    ) -> Result<Option<String>, BridgeError>;
}

/// Real HTTP bridge.
pub struct HttpBridge {
    config: NodeConfig,
}

impl HttpBridge {
    pub fn new(config: NodeConfig) -> Self {
        Self { config }
    }

    fn request(
        &self,
        method: &str,
        route: &str,
        body: Option<&Value>,
    ) -> Result<NodeResponse, BridgeError> {
        node::request(&self.config, method, route, body).map_err(BridgeError::transport)
    }

    fn expect_success(
        &self,
        method: &str,
        route: &str,
        body: Option<&Value>,
        already_markers: &[&str],
    ) -> Result<(), BridgeError> {
        let response = self.request(method, route, body)?;
        if (200..300).contains(&response.status) {
            return Ok(());
        }
        if already_markers.iter().any(|marker| {
            response_text(&response)
                .to_ascii_lowercase()
                .contains(&marker.to_ascii_lowercase())
        }) {
            return Ok(());
        }
        Err(BridgeError::from_response(&response))
    }
}

impl NodeBridge for HttpBridge {
    fn readiness(&self) -> Readiness {
        node::check(&self.config)
    }

    fn context_graph_policy(&self, context_graph_id: &str) -> Result<Option<String>, BridgeError> {
        let response = self.request("GET", "/api/context-graph/list", None)?;
        if !(200..300).contains(&response.status) {
            return Err(BridgeError::from_response(&response));
        }
        let graphs = response
            .body
            .get("contextGraphs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(graphs
            .iter()
            .find(|graph| graph.get("id").and_then(Value::as_str) == Some(context_graph_id))
            .and_then(|graph| graph.get("accessPolicy"))
            .and_then(Value::as_str)
            .map(|policy| policy.to_ascii_lowercase()))
    }

    fn create_asset(&self, context_graph_id: &str, name: &str) -> Result<(), BridgeError> {
        self.expect_success(
            "POST",
            "/api/knowledge-assets",
            Some(&json!({
                "contextGraphId": context_graph_id,
                "name": name,
            })),
            &["already exists", "alreadyexists"],
        )
    }

    fn write_quads(
        &self,
        context_graph_id: &str,
        name: &str,
        quads: &[Value],
    ) -> Result<(), BridgeError> {
        self.expect_success(
            "POST",
            &format!("/api/knowledge-assets/{name}/wm/write"),
            Some(&json!({
                "contextGraphId": context_graph_id,
                "quads": quads,
            })),
            &[],
        )
    }

    fn finalize(&self, context_graph_id: &str, name: &str) -> Result<(), BridgeError> {
        self.expect_success(
            "POST",
            &format!("/api/knowledge-assets/{name}/wm/finalize"),
            Some(&json!({"contextGraphId": context_graph_id})),
            &["already finalized", "already sealed"],
        )
    }

    fn share(&self, context_graph_id: &str, name: &str) -> Result<(), BridgeError> {
        self.expect_success(
            "POST",
            &format!("/api/knowledge-assets/{name}/swm/share"),
            Some(&json!({
                "contextGraphId": context_graph_id,
                "entities": "all",
            })),
            &["already shared", "already promoted"],
        )
    }

    fn publish(
        &self,
        context_graph_id: &str,
        name: &str,
        publish_epochs: Option<i64>,
    ) -> Result<PublishOutcome, BridgeError> {
        let response = self.request(
            "POST",
            &format!("/api/knowledge-assets/{name}/vm/publish"),
            Some(&json!({
                "contextGraphId": context_graph_id,
                "options": {"publishEpochs": publish_epochs.unwrap_or(2)},
            })),
        )?;
        if !(200..300).contains(&response.status) {
            return Err(BridgeError::from_response(&response));
        }
        let ual = response
            .body
            .get("ual")
            .and_then(Value::as_str)
            .filter(|ual| !ual.is_empty())
            .ok_or_else(|| {
                BridgeError::from_response(&NodeResponse {
                    status: 422,
                    body: json!({
                        "error": {
                            "code": "PUBLISH_NO_UAL",
                            "message": "publish response did not contain a UAL"
                        }
                    }),
                })
            })?;

        Ok(PublishOutcome {
            ual: ual.to_owned(),
            tx_hash: response
                .body
                .get("txHash")
                .and_then(Value::as_str)
                .map(str::to_owned),
            ka_id: response
                .body
                .get("kaId")
                .map(|value| value.to_string().trim_matches('"').to_owned()),
        })
    }

    fn history_ual(
        &self,
        context_graph_id: &str,
        name: &str,
    ) -> Result<Option<String>, BridgeError> {
        let response = self.request(
            "GET",
            &format!(
                "/api/knowledge-assets/{name}?contextGraphId={}",
                percent_encode(context_graph_id)
            ),
            None,
        )?;
        if !(200..300).contains(&response.status) {
            return Err(BridgeError::from_response(&response));
        }
        let state = response.body.get("state").and_then(Value::as_str);
        let ual = response
            .body
            .get("ual")
            .and_then(Value::as_str)
            .or_else(|| response.body.get("publishedUal").and_then(Value::as_str))
            .or_else(|| {
                if state == Some("published") {
                    response.body.get("reservedUal").and_then(Value::as_str)
                } else {
                    None
                }
            });
        Ok(ual.map(str::to_owned))
    }
}

fn response_text(response: &NodeResponse) -> String {
    response
        .body
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .or_else(|| response.body.get("error").and_then(Value::as_str))
        .or_else(|| response.body.get("message").and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(|| response.body.to_string())
}

fn percent_encode(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(byte as char);
        } else {
            output.push_str(&format!("%{byte:02X}"));
        }
    }
    output
}

/// Fetch CG policy without constructing a full bridge.
pub fn context_graph_policy(
    config: &NodeConfig,
    context_graph_id: &str,
) -> Result<Option<String>, BridgeError> {
    HttpBridge::new(config.clone()).context_graph_policy(context_graph_id)
}

#[cfg(test)]
mod tests {
    use super::percent_encode;

    #[test]
    fn encodes_query_values() {
        assert_eq!(percent_encode("axiom-team"), "axiom-team");
        assert_eq!(percent_encode("a b"), "a%20b");
        assert_eq!(percent_encode("a/b"), "a%2Fb");
    }
}
