use super::*;
use crate::core::providers::openai::TokenSource;
use crate::core::test_support::http::{collect_with_options, deadlines, path_tool_specs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const MODEL: &str = "claude-opus-5.6";

#[derive(Default)]
struct Tokens {
    refreshed: AtomicBool,
}

#[async_trait]
impl TokenSource for Tokens {
    async fn token(&self) -> anyhow::Result<String> {
        Ok(if self.refreshed.load(Ordering::Relaxed) {
            "fresh".into()
        } else {
            "expired".into()
        })
    }

    async fn invalidate(&self, failed: &str) -> bool {
        assert_eq!(failed, "expired");
        assert!(!self.refreshed.swap(true, Ordering::Relaxed));
        true
    }

    fn extra_headers(&self) -> Vec<(String, String)> {
        vec![
            ("copilot-integration-id".into(), "vscode-chat".into()),
            ("editor-version".into(), "test-editor/1".into()),
            ("editor-plugin-version".into(), "test-plugin/1".into()),
            ("user-agent".into(), "test-agent/1".into()),
            ("x-client".into(), "test-client".into()),
        ]
    }
}

async fn mock(
    responses: Vec<Option<String>>,
) -> (Arc<dyn Provider>, tokio::task::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut provider = AnthropicProvider::for_copilot(
        MODEL.into(),
        format!("http://{}", listener.local_addr().unwrap()),
        Arc::new(Tokens::default()),
        Some(200_000),
        vec!["low".into(), "medium".into(), "high".into()],
        deadlines(),
    );
    provider.client = reqwest::Client::builder().no_proxy().build().unwrap();
    let server = tokio::spawn(async move {
        let mut bodies: Vec<Value> = Vec::new();
        for response in responses {
            let (socket, _) =
                tokio::time::timeout(std::time::Duration::from_secs(3), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert_eq!(line, "POST /v1/messages HTTP/1.1\r\n");
            let mut headers = reqwest::header::HeaderMap::new();
            loop {
                line.clear();
                reader.read_line(&mut line).await.unwrap();
                if line == "\r\n" {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                headers.append(
                    reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                    value.trim().parse().unwrap(),
                );
            }
            let bearer = if bodies.is_empty() {
                "Bearer expired"
            } else {
                "Bearer fresh"
            };
            assert_eq!(headers["authorization"], bearer);
            assert!(!headers.contains_key("x-api-key"));
            for (name, value) in Tokens::default().extra_headers() {
                assert_eq!(headers[name.as_str()], value.as_str());
            }
            assert_eq!(headers["anthropic-version"], "2023-06-01");
            let betas: Vec<_> = headers
                .get_all("anthropic-beta")
                .iter()
                .flat_map(|v| v.to_str().unwrap().split(',').map(str::trim))
                .collect();
            assert!(betas.contains(&"interleaved-thinking-2025-05-14"));
            assert!(betas.contains(&"thinking-binding-controls-2026-08-01"));
            assert!(!betas.contains(&OAUTH_BETA));
            let mut body = vec![0; headers["content-length"].to_str().unwrap().parse().unwrap()];
            reader.read_exact(&mut body).await.unwrap();
            bodies.push(serde_json::from_slice(&body).unwrap());
            let (status, mime, body) = match response {
                Some(sse) => ("200 OK", "text/event-stream", sse),
                None => (
                    "401 Unauthorized",
                    "application/json",
                    r#"{"error":"expired token"}"#.into(),
                ),
            };
            let reply = format!("HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
        }
        bodies
    });
    (Arc::new(provider), server)
}

fn sse(blocks: Vec<(Value, Vec<Value>)>, reason: &str) -> String {
    let mut frames = vec![json!({"type":"message_start","message":{
        "type":"message","id":"msg_1","model":MODEL,"role":"assistant","content":[],
        "stop_reason":null,"usage":{"input_tokens":23,"output_tokens":1}
    }})];
    for (index, (block, deltas)) in blocks.into_iter().enumerate() {
        frames.push(json!({"type":"content_block_start","index":index,"content_block":block}));
        for delta in deltas {
            frames.push(json!({"type":"content_block_delta","index":index,"delta":delta}));
        }
        frames.push(json!({"type":"content_block_stop","index":index}));
    }
    frames.push(json!({"type":"message_delta","delta":{"stop_reason":reason,"stop_sequence":null},"usage":{"output_tokens":42}}));
    frames.push(json!({"type":"message_stop"}));
    frames
        .iter()
        .map(|frame| {
            format!(
                "event: {}\ndata: {frame}\n\n",
                frame["type"].as_str().unwrap()
            )
        })
        .collect()
}

#[tokio::test]
async fn resumed_chat_history_never_sends_opaque_or_empty_blocks_to_messages() {
    let provider = AnthropicProvider::for_copilot(
        MODEL.into(),
        "https://example.invalid/v1/".into(),
        Arc::new(Tokens::default()),
        None,
        vec!["high".into(), "xhigh".into()],
        deadlines(),
    );
    let legacy = ContentBlock::Thinking {
        thinking: "legacy".into(),
        signature: crate::core::providers::codec::copilot_signature("old"),
    };
    let mut opts = options();
    opts.cache = true;
    opts.reasoning = ReasoningEffort::Max;
    opts.max_tokens = Some(2048);
    opts.messages.extend([
        Message {
            role: Role::Assistant,
            content: vec![legacy.clone()],
        },
        Message {
            role: Role::Assistant,
            content: vec![
                legacy,
                ContentBlock::Text {
                    text: "visible".into(),
                },
                ContentBlock::Thinking {
                    thinking: "native".into(),
                    signature: "new".into(),
                },
            ],
        },
        Message::user_text("continue"),
    ]);
    let body = provider.build_body(&opts, true);
    assert_eq!(body["messages"].as_array().unwrap().len(), 3);
    assert_eq!(
        body["messages"][1]["content"],
        json!([
            {"type":"text", "text":"visible"},
            {"type":"thinking", "thinking":"native", "signature":"new"}
        ])
    );
    assert_eq!(body["max_tokens"], 2048);
    assert_eq!(body["output_config"]["effort"], "xhigh");
    let req = provider.request(&body).await.unwrap().0.build().unwrap();
    assert_eq!(req.url().path(), "/v1/messages");
    assert!(!req.headers().contains_key("copilot-vision-request"));
}

#[tokio::test]
async fn binding_beta_tracks_the_model_and_thinking_mode() {
    for (model, effort, adaptive, binding) in [
        ("Claude-Opus-4.6", ReasoningEffort::High, true, false),
        ("claude-opus-5-20260901", ReasoningEffort::High, true, false),
        ("claude-sonnet-5-5", ReasoningEffort::High, true, true),
        (MODEL, ReasoningEffort::Off, false, false),
    ] {
        let provider = AnthropicProvider::for_copilot(
            model.into(),
            "https://example.invalid".into(),
            Arc::new(Tokens::default()),
            None,
            vec![],
            deadlines(),
        );
        let body = provider.build_body(
            &GenerateOptions {
                reasoning: effort,
                ..options()
            },
            true,
        );
        assert_eq!(body["thinking"]["type"] == "adaptive", adaptive);
        assert_eq!(body["thinking"].get("block_binding").is_some(), binding);
        let req = provider.request(&body).await.unwrap().0.build().unwrap();
        assert_eq!(
            req.headers()["anthropic-beta"]
                .to_str()
                .unwrap()
                .contains(BINDING_BETA),
            binding
        );
    }
}

fn options() -> GenerateOptions {
    GenerateOptions {
        messages: vec![Message::user_text("Compare a.rs and b.rs")],
        tools: path_tool_specs(),
        reasoning: ReasoningEffort::High,
        cache: false,
        ..Default::default()
    }
}

#[tokio::test]
async fn second_unauthorized_is_terminal_after_one_copilot_refresh() {
    let (provider, server) = mock(vec![None, None]).await;
    let events = collect_with_options(provider, options()).await;
    let requests = server.await.unwrap();
    assert_eq!(requests[0], requests[1]);
    assert!(
        matches!(events.as_slice(), [StreamEvent::Error { message }] if message.contains("copilot 401 Unauthorized")),
        "{events:?}"
    );
}

#[tokio::test]
async fn copilot_messages_replays_signed_and_redacted_blocks_before_parallel_tool_results() {
    let calls = sse(
        vec![
            (
                json!({"type":"thinking","thinking":""}),
                vec![
                    json!({"type":"thinking_delta","thinking":"Compare files."}),
                    json!({"type":"signature_delta","signature":"sig-"}),
                    json!({"type":"signature_delta","signature":"first"}),
                ],
            ),
            (
                json!({"type":"redacted_thinking","data":"opaque-data"}),
                vec![],
            ),
            (
                json!({"type":"thinking","thinking":""}),
                vec![
                    json!({"type":"thinking_delta","thinking":"Read both."}),
                    json!({"type":"signature_delta","signature":"sig-second"}),
                ],
            ),
            (
                json!({"type":"tool_use","id":"toolu_a","name":"read_file","input":{}}),
                vec![
                    json!({"type":"input_json_delta","partial_json":"{\"path\":"}),
                    json!({"type":"input_json_delta","partial_json":"\"a.rs\"}"}),
                ],
            ),
            (
                json!({"type":"tool_use","id":"toolu_b","name":"read_file","input":{}}),
                vec![json!({"type":"input_json_delta","partial_json":"{\"path\":\"b.rs\"}"})],
            ),
        ],
        "tool_use",
    );
    let answer = sse(
        vec![(
            json!({"type":"text","text":""}),
            vec![json!({"type":"text_delta","text":"Equal."})],
        )],
        "end_turn",
    );
    let (provider, server) = mock(vec![None, Some(calls), Some(answer)]).await;
    assert_eq!(provider.name(), "copilot");
    assert_eq!(provider.context_window(), 200_000);
    let mut opts = options();
    let events = collect_with_options(provider.clone(), opts.clone()).await;
    let thinking: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::ReasoningDelta { block_id, text, .. } => {
                Some((block_id.as_str(), text.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(thinking, [("0", "Compare files."), ("2", "Read both.")]);
    let Some(StreamEvent::MessageStop { completion }) = events.last() else {
        panic!("missing tool calls: {events:?}")
    };
    assert_eq!(completion.stop_reason, StopReason::ToolUse);
    assert_eq!(completion.usage.input_tokens, 23);
    assert_eq!(completion.usage.output_tokens, 42);
    opts.messages.push(completion.message.clone());
    for id in ["toolu_a", "toolu_b"] {
        opts.messages.push(Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: id.into(),
                content: "same".into(),
                is_error: Some(false),
            }],
        });
    }
    let events = collect_with_options(provider, opts).await;
    let requests = server.await.unwrap();
    assert_eq!(requests[0], requests[1]);
    for body in &requests {
        assert_eq!(body["model"], MODEL);
        assert_eq!(body["stream"], true);
        assert_eq!(body["thinking"]["type"], "adaptive");
        assert_eq!(
            body["thinking"]["block_binding"]["prefix_mismatch_behavior"],
            "drop_block"
        );
        assert_eq!(body["output_config"]["effort"], "high");
        assert!(body["thinking"].get("budget_tokens").is_none());
    }
    let messages = &requests[2]["messages"];
    assert_eq!(messages.as_array().unwrap().len(), 3);
    assert_eq!(messages[0], requests[1]["messages"][0]);
    assert_eq!(
        messages[1],
        json!({"role":"assistant","content":[
            {"type":"thinking","thinking":"Compare files.","signature":"sig-first"},
            {"type":"redacted_thinking","data":"opaque-data"},
            {"type":"thinking","thinking":"Read both.","signature":"sig-second"},
            {"type":"tool_use","id":"toolu_a","name":"read_file","input":{"path":"a.rs"}},
            {"type":"tool_use","id":"toolu_b","name":"read_file","input":{"path":"b.rs"}}
        ]})
    );
    assert_eq!(
        messages[2],
        json!({"role":"user","content":[
            {"type":"tool_result","tool_use_id":"toolu_a","content":"same","is_error":false},
            {"type":"tool_result","tool_use_id":"toolu_b","content":"same","is_error":false}
        ]})
    );
    assert!(
        matches!(events.last(), Some(StreamEvent::MessageStop { completion }) if completion.stop_reason == StopReason::EndTurn && completion.message.text() == "Equal."),
        "{events:?}"
    );
}
