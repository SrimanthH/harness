use std::collections::VecDeque;
use std::sync::Mutex;

use anyhow::anyhow;
use async_trait::async_trait;

use super::{Backend, Model, ToolSchema};
use crate::message::{Message, Reply};

/// What `complete` was called with, kept so tests can check the brief.
#[derive(Debug, Clone)]
pub struct RecordedCall {
    pub system: String,
    pub messages: Vec<Message>,
    pub tool_names: Vec<String>,
}

/// Scripted stand-in for either model. Replays replies in order and records
/// every call. Construct it with `Backend::Local` or `Backend::Cloud`.
pub struct FakeModel {
    backend: Backend,
    name: String,
    replies: Mutex<VecDeque<anyhow::Result<Reply>>>,
    calls: Mutex<Vec<RecordedCall>>,
}

impl FakeModel {
    pub fn new(backend: Backend, replies: Vec<anyhow::Result<Reply>>) -> FakeModel {
        let name = match backend {
            Backend::Local => "fake-local",
            Backend::Cloud => "fake-cloud",
        };
        FakeModel {
            backend,
            name: name.to_string(),
            replies: Mutex::new(replies.into()),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub fn calls(&self) -> Vec<RecordedCall> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl Model for FakeModel {
    fn backend(&self) -> Backend {
        self.backend
    }

    fn name(&self) -> &str {
        &self.name
    }

    async fn complete(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        _max_tokens: u32,
    ) -> anyhow::Result<Reply> {
        self.calls.lock().unwrap().push(RecordedCall {
            system: system.to_string(),
            messages: messages.to_vec(),
            tool_names: tools.iter().map(|t| t.name.clone()).collect(),
        });
        let next = self.replies.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Err(anyhow!("fake model: no more replies")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{ContentBlock, StopReason, Usage};

    fn text_reply(text: &str) -> Reply {
        Reply {
            content: vec![ContentBlock::Text { text: text.into() }],
            stop_reason: StopReason::EndTurn,
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
            },
        }
    }

    #[tokio::test]
    async fn replays_in_order_then_errors() {
        let r1 = text_reply("a");
        let m = FakeModel::new(Backend::Local, vec![Ok(r1.clone())]);
        assert_eq!(m.complete("s", &[], &[], 10).await.unwrap(), r1);
        assert!(m.complete("s", &[], &[], 10).await.is_err());
        assert_eq!(m.calls().len(), 2);
        assert_eq!(m.calls()[0].system, "s");
    }

    #[tokio::test]
    async fn reports_the_backend_it_was_built_for() {
        let local = FakeModel::new(Backend::Local, vec![]);
        let cloud = FakeModel::new(Backend::Cloud, vec![]);
        assert_eq!(local.backend(), Backend::Local);
        assert_eq!(cloud.backend(), Backend::Cloud);
        assert_eq!(cloud.name(), "fake-cloud");
    }

    #[tokio::test]
    async fn records_tool_names_it_was_offered() {
        let m = FakeModel::new(Backend::Cloud, vec![Ok(text_reply("x"))]);
        let tools = vec![ToolSchema {
            name: "read_file".into(),
            description: "read a file".into(),
            input_schema: serde_json::json!({ "type": "object" }),
        }];
        m.complete("s", &[], &tools, 10).await.unwrap();
        assert_eq!(m.calls()[0].tool_names, vec!["read_file".to_string()]);
    }
}
