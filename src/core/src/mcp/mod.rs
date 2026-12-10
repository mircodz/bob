//! MCP uses JSON-RPC over stdio or HTTP with JSON/SSE replies.

mod http;
mod stdio;

use crate::core::config::McpServerConfig;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;

#[async_trait]
pub trait Transport: Send + Sync {
    /// JSON-RPC errors become `Err`, not successful results.
    async fn request(&self, method: &str, params: Value) -> anyhow::Result<Value>;
    /// Notifications expect no reply; delivery errors are ignored.
    async fn notify(&self, method: &str, params: Value);

    fn is_closed(&self) -> bool {
        false
    }
}

pub(crate) const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
const MAX_DISCOVERY_PAGES: usize = 128;
const MAX_DISCOVERED_TOOLS: usize = 4096;

#[derive(Clone, Debug)]
pub struct McpToolMetadata {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

pub fn tool_result_text(result: &Value) -> String {
    let text = result
        .get("content")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .map(|part| match part["type"].as_str() {
                    Some("text") => part["text"].as_str().unwrap_or("").to_string(),
                    _ => part.to_string(),
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    match result.get("structuredContent") {
        Some(structured) if !text.is_empty() => {
            format!("{text}\n\nStructured content:\n{structured}")
        }
        Some(structured) => structured.to_string(),
        None => text,
    }
}

#[derive(Clone)]
pub struct McpClient {
    transport: Arc<dyn Transport>,
}

impl McpClient {
    pub async fn connect_in(
        cfg: &McpServerConfig,
        workspace: &std::path::Path,
    ) -> anyhow::Result<McpClient> {
        let transport: Arc<dyn Transport> = if cfg.is_http() {
            Arc::new(http::HttpTransport::connect(cfg).await?)
        } else {
            Arc::new(stdio::StdioTransport::connect(cfg, Some(workspace)).await?)
        };
        Self::from_transport(transport).await
    }

    pub async fn from_transport(transport: Arc<dyn Transport>) -> anyhow::Result<Self> {
        let client = McpClient { transport };

        client
            .transport
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "bob", "version": env!("CARGO_PKG_VERSION") }
                }),
            )
            .await?;
        client
            .transport
            .notify("notifications/initialized", json!({}))
            .await;

        Ok(client)
    }

    pub fn is_closed(&self) -> bool {
        self.transport.is_closed()
    }

    pub async fn list_tools_raw(&self) -> anyhow::Result<Vec<McpToolMetadata>> {
        let mut out = Vec::new();
        let mut cursor = None;
        let mut cursors = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        let mut bytes = 0;
        for _ in 0..MAX_DISCOVERY_PAGES {
            let params = cursor
                .as_ref()
                .map(|cursor| json!({"cursor":cursor}))
                .unwrap_or_else(|| json!({}));
            let result = self.transport.request("tools/list", params).await?;
            bytes += serde_json::to_vec(&result)?.len();
            anyhow::ensure!(bytes <= MAX_FRAME_BYTES, "MCP discovery exceeds byte limit");
            let tools = result
                .get("tools")
                .and_then(Value::as_array)
                .ok_or_else(|| anyhow::anyhow!("MCP discovery response has no tools array"))?;
            for tool in tools {
                let Some(name) = tool["name"].as_str().filter(|name| !name.is_empty()) else {
                    continue;
                };
                anyhow::ensure!(
                    names.insert(name.to_string()),
                    "MCP discovery contains duplicate tool names"
                );
                anyhow::ensure!(
                    out.len() < MAX_DISCOVERED_TOOLS,
                    "MCP discovery exceeds tool limit"
                );
                out.push(McpToolMetadata {
                    name: name.to_string(),
                    description: tool["description"].as_str().unwrap_or("").to_string(),
                    input_schema: tool
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({"type":"object","properties":{}})),
                });
            }
            match result.get("nextCursor") {
                None | Some(Value::Null) => return Ok(out),
                Some(Value::String(next)) if !next.is_empty() => {
                    anyhow::ensure!(
                        cursors.insert(next.clone()),
                        "MCP discovery cursor repeated"
                    );
                    cursor = Some(next.clone());
                }
                _ => anyhow::bail!("MCP discovery cursor is invalid"),
            }
        }
        anyhow::bail!("MCP discovery exceeds page limit")
    }

    pub async fn call_tool_raw(&self, name: &str, args: Value) -> anyhow::Result<Value> {
        let result = self
            .transport
            .request("tools/call", json!({"name":name,"arguments":args}))
            .await?;
        anyhow::ensure!(result.is_object(), "MCP tool response is not an object");
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct ExpectedRequest {
        method: &'static str,
        params: Value,
        reply: anyhow::Result<Value>,
    }

    struct ScriptedTransport(Mutex<VecDeque<ExpectedRequest>>);

    #[async_trait]
    impl Transport for ScriptedTransport {
        async fn request(&self, method: &str, params: Value) -> anyhow::Result<Value> {
            let expected = self
                .0
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected request");
            assert_eq!(method, expected.method);
            assert_eq!(params, expected.params);
            expected.reply
        }

        async fn notify(&self, method: &str, _params: Value) {
            panic!("unexpected notification: {method}");
        }
    }

    fn scripted_client(requests: Vec<ExpectedRequest>) -> (McpClient, Arc<ScriptedTransport>) {
        let transport = Arc::new(ScriptedTransport(Mutex::new(requests.into())));
        (
            McpClient {
                transport: transport.clone(),
            },
            transport,
        )
    }

    #[tokio::test]
    async fn raw_discovery_follows_cursors_and_raw_call_preserves_all_metadata() {
        let response = json!({"content":[],"structuredContent":{"value":1},"isError":true,"_meta":{"trace":"fixture"}});
        let (client, transport) = scripted_client(vec![
            ExpectedRequest {
                method: "tools/list",
                params: json!({}),
                reply: Ok(json!({"tools":[{"name":"first"}],"nextCursor":"page-two"})),
            },
            ExpectedRequest {
                method: "tools/list",
                params: json!({"cursor":"page-two"}),
                reply: Ok(json!({"tools":[{"name":"second","inputSchema":{"type":"object"}}]})),
            },
            ExpectedRequest {
                method: "tools/call",
                params: json!({"name":"second","arguments":{"x":1}}),
                reply: Ok(response.clone()),
            },
        ]);
        let tools = client.list_tools_raw().await.unwrap();
        assert_eq!(
            tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "second"]
        );
        assert_eq!(
            client
                .call_tool_raw("second", json!({"x":1}))
                .await
                .unwrap(),
            response
        );
        assert!(transport.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn discovery_rejects_duplicate_names_cursors_and_invalid_pages() {
        for second in [
            json!({"tools":[],"nextCursor":"again"}),
            json!({"tools":[{"name":"first"}]}),
            json!({"tools":[],"nextCursor":true}),
            json!({"unexpected":[]}),
        ] {
            let (client, _) = scripted_client(vec![
                ExpectedRequest {
                    method: "tools/list",
                    params: json!({}),
                    reply: Ok(json!({"tools":[{"name":"first"}],"nextCursor":"again"})),
                },
                ExpectedRequest {
                    method: "tools/list",
                    params: json!({"cursor":"again"}),
                    reply: Ok(second),
                },
            ]);
            assert!(client.list_tools_raw().await.is_err());
        }
    }

    #[tokio::test]
    async fn discovery_is_bounded_even_when_every_page_has_a_new_cursor() {
        let requests = (0..MAX_DISCOVERY_PAGES)
            .map(|page| ExpectedRequest {
                method: "tools/list",
                params: if page == 0 {
                    json!({})
                } else {
                    json!({"cursor":page.to_string()})
                },
                reply: Ok(json!({"tools":[],"nextCursor":(page+1).to_string()})),
            })
            .collect();
        let (client, transport) = scripted_client(requests);
        assert!(client
            .list_tools_raw()
            .await
            .unwrap_err()
            .to_string()
            .contains("page limit"));
        assert!(transport.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn listed_tools_preserve_metadata_and_skip_unnamed_entries() {
        let schema = json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"],"additionalProperties":false});
        let arguments = json!({"query":"é😀","nested":{"values":[1,null,true]}});
        let (client, transport) = scripted_client(vec![
            ExpectedRequest {
                method: "tools/list",
                params: json!({}),
                reply: Ok(json!({"tools":[
                    {"name":"search","description":"Search a project","inputSchema":schema},
                    {"name":"ping"},
                    {"name":""},
                    {"description":"unnamed"},
                    {"name":42}
                ]})),
            },
            ExpectedRequest {
                method: "tools/call",
                params: json!({"name":"search","arguments":arguments}),
                reply: Ok(json!({"content":[{"type":"text","text":"found"}]})),
            },
        ]);
        let tools = client.list_tools_raw().await.unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].name, "search");
        assert_eq!(tools[0].description, "Search a project");
        assert_eq!(tools[0].input_schema, schema);
        assert_eq!(tools[1].name, "ping");
        assert_eq!(tools[1].description, "");
        assert_eq!(
            tools[1].input_schema,
            json!({"type":"object","properties":{}})
        );
        let result = client.call_tool_raw("search", arguments).await.unwrap();
        assert_eq!(tool_result_text(&result), "found");
        assert!(transport.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn content_blocks_keep_order_and_non_text_payloads() {
        let image = json!({"type":"image","data":"AA==","mimeType":"image/png"});
        let resource =
            json!({"type":"resource","resource":{"uri":"file:///fixture.rs","text":"source"}});
        let (client, transport) = scripted_client(vec![ExpectedRequest {
            method: "tools/call",
            params: json!({"name":"inspect","arguments":{}}),
            reply: Ok(json!({"content":[
                {"type":"text","text":"first\nsecond"}, image,
                {"type":"text","text":""}, resource,
                {"type":"text","text":"last"}
            ]})),
        }]);
        let result = client.call_tool_raw("inspect", json!({})).await.unwrap();
        assert_eq!(
            tool_result_text(&result),
            format!("first\nsecond\n{image}\n\n{resource}\nlast")
        );
        assert!(transport.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn transport_errors_propagate_through_listing_and_tool_calls() {
        let (client, transport) = scripted_client(vec![
            ExpectedRequest {
                method: "tools/list",
                params: json!({}),
                reply: Err(anyhow::anyhow!("list denied")),
            },
            ExpectedRequest {
                method: "tools/call",
                params: json!({"name":"run","arguments":{"x":1}}),
                reply: Err(anyhow::anyhow!("connection lost")),
            },
        ]);
        assert_eq!(
            client.list_tools_raw().await.unwrap_err().to_string(),
            "list denied"
        );
        assert_eq!(
            client
                .call_tool_raw("run", json!({"x":1}))
                .await
                .unwrap_err()
                .to_string(),
            "connection lost"
        );
        assert!(transport.0.lock().unwrap().is_empty());
    }
}
