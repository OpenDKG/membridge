//! Manual offline export of a local memory.
//!
//! Export is read-only and never contacts a node. The JSON-LD document uses a
//! local, explicitly versioned mapping; the N-Quads form is a deterministic
//! projection of the same fields. Neither is a claim of DKG interoperability.

use serde_json::{Value, json};
use thiserror::Error;

use crate::db::MemoryRecord;

const MB: &str = "https://membridge.dev/ns/v1#";
const RDF_JSON: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#JSON";

/// Errors from export rendering.
#[derive(Debug, Error)]
pub enum ExportError {
    #[error("memory data cannot be serialized: {0}")]
    Serialize(#[from] serde_json::Error),
}

/// Render a self-contained JSON-LD document for one memory.
pub fn to_jsonld(memory: &MemoryRecord) -> Value {
    let mut document = json!({
        "@context": {
            "schema": "https://schema.org/",
            "mb": MB
        },
        "@id": format!("urn:membridge:memory:{}", memory.id),
        "@type": "mb:Memory",
        "schema:name": memory.title,
        "mb:namespace": memory.namespace,
        "mb:memoryType": memory.memory_type,
        "mb:tags": memory.tags,
        "mb:contentHash": memory.content_hash,
        "mb:visibility": memory.visibility.as_str(),
        "mb:createdAt": memory.created_at,
        "mb:updatedAt": memory.updated_at,
        "mb:data": memory.data
    });

    if let Some(context_graph) = &memory.context_graph_id {
        document["mb:contextGraphId"] = Value::String(context_graph.clone());
    }
    if let Some(ual) = &memory.ual {
        document["mb:ual"] = Value::String(ual.clone());
    }

    document
}

/// Render one memory as N-Quads. Output is deterministic for a fixed record.
pub fn to_nquads(memory: &MemoryRecord) -> Result<String, ExportError> {
    let subject = format!("<urn:membridge:memory:{}>", memory.id);
    let mut output = String::new();

    push_line(
        &mut output,
        &subject,
        "<https://schema.org/name>",
        &literal(&memory.title),
    );
    push_line(
        &mut output,
        &subject,
        &format!("<{MB}namespace>"),
        &literal(&memory.namespace),
    );
    push_line(
        &mut output,
        &subject,
        &format!("<{MB}memoryType>"),
        &literal(&memory.memory_type),
    );
    push_line(
        &mut output,
        &subject,
        &format!("<{MB}contentHash>"),
        &literal(&memory.content_hash),
    );
    push_line(
        &mut output,
        &subject,
        &format!("<{MB}visibility>"),
        &literal(memory.visibility.as_str()),
    );
    push_line(
        &mut output,
        &subject,
        &format!("<{MB}createdAt>"),
        &literal(&memory.created_at),
    );
    push_line(
        &mut output,
        &subject,
        &format!("<{MB}updatedAt>"),
        &literal(&memory.updated_at),
    );

    for tag in &memory.tags {
        push_line(&mut output, &subject, &format!("<{MB}tag>"), &literal(tag));
    }
    if let Some(context_graph) = &memory.context_graph_id {
        push_line(
            &mut output,
            &subject,
            &format!("<{MB}contextGraphId>"),
            &literal(context_graph),
        );
    }
    if let Some(ual) = &memory.ual {
        push_line(&mut output, &subject, &format!("<{MB}ual>"), &literal(ual));
    }

    let data = serde_json::to_string(&memory.data)?;
    output.push_str(&format!(
        "{subject} <{MB}data> \"{}\"^^<{RDF_JSON}> .\n",
        escape_literal(&data)
    ));

    Ok(output)
}

fn push_line(output: &mut String, subject: &str, predicate: &str, object: &str) {
    output.push_str(&format!("{subject} {predicate} {object} .\n"));
}

fn literal(value: &str) -> String {
    format!("\"{}\"", escape_literal(value))
}

fn escape_literal(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\\""),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            ch if (ch as u32) < 0x20 => output.push_str(&format!("\\u{:04X}", ch as u32)),
            ch => output.push(ch),
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{to_jsonld, to_nquads};
    use crate::db::{MemoryRecord, Visibility};
    use crate::time::now_rfc3339;

    fn record() -> MemoryRecord {
        MemoryRecord {
            id: "mb_01JTEST".to_owned(),
            namespace: "axiom-workspace".to_owned(),
            memory_type: "finding".to_owned(),
            title: "Line\nbreak \"quoted\"".to_owned(),
            tags: vec!["security".to_owned(), "high".to_owned()],
            visibility: Visibility::Local,
            content_hash: "sha256:abc".to_owned(),
            created_at: now_rfc3339(),
            updated_at: now_rfc3339(),
            context_graph_id: None,
            ual: None,
            data: json!({"agent": "claude-code", "note": "line\nbreak"}),
            source: crate::db::MemorySource::Local,
        }
    }

    #[test]
    fn jsonld_has_stable_local_shape() {
        let document = to_jsonld(&record());
        assert_eq!(document["@type"], "mb:Memory");
        assert_eq!(document["mb:namespace"], "axiom-workspace");
        assert_eq!(document["mb:visibility"], "local");
        assert!(document.get("mb:ual").is_none());
        assert_eq!(document["mb:data"]["agent"], "claude-code");
    }

    #[test]
    fn nquads_escapes_literals_and_keeps_json() {
        let nquads = to_nquads(&record()).unwrap();
        assert!(nquads.contains("<urn:membridge:memory:mb_01JTEST> <https://schema.org/name>"));
        assert!(nquads.contains("Line\\nbreak \\\"quoted\\\""));
        assert!(nquads.contains("<https://membridge.dev/ns/v1#tag> \"security\""));
        assert!(nquads.contains("^^<http://www.w3.org/1999/02/22-rdf-syntax-ns#JSON>"));
        assert!(nquads.ends_with(".\n"));
        assert!(!nquads.contains('\n') || nquads.lines().all(|line| line.ends_with(" .")));
    }

    #[test]
    fn nquads_rejects_control_characters_in_literals() {
        let mut memory = record();
        memory.title = "bad\u{01}title".to_owned();
        let nquads = to_nquads(&memory).unwrap();
        assert!(nquads.contains("bad\\u0001title"));
    }
}
