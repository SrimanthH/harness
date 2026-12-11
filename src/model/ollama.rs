use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{anyhow, bail, Context};
use async_trait::async_trait;
use serde_json::{json, Value};

use super::{Backend, Model, ToolSchema};
use crate::config::LocalCfg;
use crate::message::{ContentBlock, Message, Reply, Role, StopReason, Usage};

/// Local backend for Ollama's `/api/chat`. Stateless: every request carries the
/// full message list, and nothing is kept on the server between calls.
pub struct OllamaModel {
    client: reqwest::Client,
    url: String,
    model: String,
    context_window: u32,
    keep_alive_secs: i64,
    next_call_id: AtomicU64,
}

impl OllamaModel {
    pub fn new(cfg: &LocalCfg) -> OllamaModel {
        OllamaModel {
            client: reqwest::Client::new(),
            url: format!("{}/api/chat", cfg.endpoint.trim_end_matches('/')),
            model: cfg.model.clone(),
            context_window: cfg.context_window,
            keep_alive_secs: cfg.keep_alive_secs,
            next_call_id: AtomicU64::new(0),
        }
    }

    /// Ollama gives tool calls no id, so one is made per call. Ids are unique
    /// across the whole backend, so a result always finds its own call.
    fn next_id(&self) -> String {
        format!("call_{}", self.next_call_id.fetch_add(1, Ordering::Relaxed))
    }

    fn parse_reply(&self, body: &Value) -> anyhow::Result<Reply> {
        let msg = body
            .get("message")
            .ok_or_else(|| anyhow!("ollama reply has no message"))?;
        let text = msg.get("content").and_then(Value::as_str).unwrap_or("");
        let calls = msg
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if text.is_empty() && calls.is_empty() {
            bail!("ollama: empty reply");
        }

        let mut content = Vec::new();
        if !text.is_empty() {
            content.push(ContentBlock::Text { text: text.to_string() });
        }
        for call in &calls {
            let function = call.get("function").unwrap_or(&Value::Null);
            let name = function
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("ollama tool call has no name"))?;
            content.push(ContentBlock::ToolUse {
                id: self.next_id(),
                name: name.to_string(),
                input: function.get("arguments").cloned().unwrap_or_else(|| json!({})),
            });
        }

        let stop_reason = if !calls.is_empty() {
            StopReason::ToolUse
        } else if body.get("done_reason").and_then(Value::as_str) == Some("length") {
            StopReason::MaxTokens
        } else {
            StopReason::EndTurn
        };

        Ok(Reply {
            content,
            stop_reason,
            usage: Usage {
                input_tokens: count(body, "prompt_eval_count"),
                output_tokens: count(body, "eval_count"),
            },
        })
    }
}

fn count(body: &Value, key: &str) -> u32 {
    body.get(key).and_then(Value::as_u64).unwrap_or(0) as u32
}

/// Converts our messages to Ollama's shape. Tool results need the tool's name,
/// which Ollama requires, so names are looked up from the earlier tool calls.
fn to_wire(system: &str, messages: &[Message]) -> Vec<Value> {
    let mut names: HashMap<&str, &str> = HashMap::new();
    for m in messages {
        for block in &m.content {
            if let ContentBlock::ToolUse { id, name, .. } = block {
                names.insert(id.as_str(), name.as_str());
            }
        }
    }

    let mut out = vec![json!({ "role": "system", "content": system })];
    for m in messages {
        let texts: Vec<&str> = m
            .content
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        match m.role {
            Role::Assistant => {
                let mut msg = json!({ "role": "assistant", "content": texts.join("\n") });
                let calls: Vec<Value> = m
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::ToolUse { name, input, .. } => {
                            Some(json!({ "function": { "name": name, "arguments": input } }))
                        }
                        _ => None,
                    })
                    .collect();
                if !calls.is_empty() {
                    msg["tool_calls"] = Value::from(calls);
                }
                out.push(msg);
            }
            Role::User => {
                if !texts.is_empty() {
                    out.push(json!({ "role": "user", "content": texts.join("\n") }));
                }
                for block in &m.content {
                    if let ContentBlock::ToolResult { tool_use_id, content, .. } = block {
                        let tool_name = names.get(tool_use_id.as_str()).copied().unwrap_or("unknown");
                        out.push(json!({ "role": "tool", "content": content, "tool_name": tool_name }));
                    }
                }
            }
        }
    }
    out
}

#[async_trait]
impl Model for OllamaModel {
    fn backend(&self) -> Backend {
        Backend::Local
    }

    fn name(&self) -> &str {
        &self.model
    }

    async fn complete(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        max_tokens: u32,
    ) -> anyhow::Result<Reply> {
        let mut body = json!({
            "model": self.model,
            "messages": to_wire(system, messages),
            "stream": false,
            "keep_alive": self.keep_alive_secs,
            "options": {
                "num_ctx": self.context_window,
                "num_predict": max_tokens,
                "temperature": 0,
            },
        });
        if !tools.is_empty() {
            body["tools"] = tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.input_schema,
                        },
                    })
                })
                .collect::<Vec<Value>>()
                .into();
        }

        let resp = self
            .client
            .post(&self.url)
            .json(&body)
            .send()
            .await
            .with_context(|| format!("calling ollama at {}", self.url))?;
        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            bail!("ollama returned {status}: {text}");
        }
        let value: Value = resp.json().await.context("ollama reply is not JSON")?;
        self.parse_reply(&value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;

    fn model_for(server: &MockServer) -> OllamaModel {
        OllamaModel::new(&LocalCfg {
            endpoint: server.base_url(),
            ..Default::default()
        })
    }

    fn read_file_schema() -> ToolSchema {
        ToolSchema {
            name: "read_file".into(),
            description: "read a file".into(),
            input_schema: json!({ "type": "object" }),
        }
    }

    #[tokio::test]
    async fn maps_tool_call_reply_and_usage() {
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(|when, then| {
                when.method(POST).path("/api/chat");
                then.status(200).json_body(json!({
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "tool_calls": [{ "function": { "name": "read_file", "arguments": { "path": "a" } } }]
                    },
                    "done_reason": "stop",
                    "prompt_eval_count": 10,
                    "eval_count": 5
                }));
            })
            .await;

        let reply = model_for(&server)
            .complete("sys", &[Message::user_text("hi")], &[], 100)
            .await
            .unwrap();
        mock.assert_async().await;
        assert_eq!(reply.stop_reason, StopReason::ToolUse);
        assert_eq!(reply.usage, Usage { input_tokens: 10, output_tokens: 5 });
        match &reply.content[0] {
            ContentBlock::ToolUse { name, input, .. } => {
                assert_eq!(name, "read_file");
                assert_eq!(input, &json!({ "path": "a" }));
            }
            other => panic!("expected tool use, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn maps_text_reply_to_end_turn() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/api/chat");
                then.status(200)
                    .json_body(json!({ "message": { "role": "assistant", "content": "hi" }, "done_reason": "stop" }));
            })
            .await;
        let reply = model_for(&server)
            .complete("sys", &[Message::user_text("hi")], &[], 100)
            .await
            .unwrap();
        assert_eq!(reply.stop_reason, StopReason::EndTurn);
        assert_eq!(reply.content, vec![ContentBlock::Text { text: "hi".into() }]);
    }

    #[tokio::test]
    async fn sends_tools_context_window_keep_alive_and_zero_temperature() {
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/api/chat")
                    .body_contains("\"name\":\"read_file\"")
                    .body_contains("\"num_ctx\":32768")
                    .body_contains("\"temperature\":0")
                    .body_contains("\"keep_alive\":0")
                    .body_contains("\"stream\":false");
                then.status(200)
                    .json_body(json!({ "message": { "role": "assistant", "content": "ok" } }));
            })
            .await;
        model_for(&server)
            .complete("sys", &[Message::user_text("hi")], &[read_file_schema()], 100)
            .await
            .unwrap();
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn tool_result_carries_the_tool_name() {
        let server = MockServer::start_async().await;
        let mock = server
            .mock_async(|when, then| {
                when.method(POST)
                    .path("/api/chat")
                    .body_contains("\"role\":\"tool\"")
                    .body_contains("\"tool_name\":\"read_file\"");
                then.status(200)
                    .json_body(json!({ "message": { "role": "assistant", "content": "ok" } }));
            })
            .await;
        let history = vec![
            Message::user_text("task"),
            Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    id: "x".into(),
                    name: "read_file".into(),
                    input: json!({ "path": "a" }),
                }],
            },
            Message {
                role: Role::User,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "x".into(),
                    content: "1\ta".into(),
                    is_error: false,
                }],
            },
        ];
        model_for(&server).complete("sys", &history, &[], 100).await.unwrap();
        mock.assert_async().await;
    }

    #[tokio::test]
    async fn http_error_is_an_error_not_a_panic() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/api/chat");
                then.status(500).body("boom");
            })
            .await;
        let res = model_for(&server)
            .complete("sys", &[Message::user_text("hi")], &[], 100)
            .await;
        assert!(res.is_err());
    }

    #[tokio::test]
    async fn empty_reply_is_an_error() {
        let server = MockServer::start_async().await;
        server
            .mock_async(|when, then| {
                when.method(POST).path("/api/chat");
                then.status(200)
                    .json_body(json!({ "message": { "role": "assistant", "content": "" } }));
            })
            .await;
        let err = model_for(&server)
            .complete("sys", &[Message::user_text("hi")], &[], 100)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("empty reply"));
    }
}
