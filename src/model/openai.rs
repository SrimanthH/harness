use std::time::Duration;

use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{Backend, Model, ToolSchema};
use crate::message::{ContentBlock, Message, Reply, StopReason, Usage};
use crate::secret::Secret;

pub struct OpenAiModel {
    model: String,
    key: Secret,
    client: reqwest::Client,
    endpoint: String,
}

#[derive(Debug, Deserialize)]
pub struct CloudAdvice {
    pub next_step: String,
    pub summary: String,
}

impl OpenAiModel {
    pub fn new(model: String, key: Secret) -> Result<Self> {
        Ok(Self {
            model,
            key,
            client: reqwest::Client::builder().timeout(Duration::from_secs(120)).build()?,
            endpoint: "https://api.openai.com/v1/responses".into(),
        })
    }

    fn request(&self, instructions: &str, messages: &[Message], max_tokens: u32) -> Result<Value> {
        let [message] = messages else {
            bail!("OpenAI expects one self-contained task snapshot");
        };
        let [ContentBlock::Text { text }] = message.content.as_slice() else {
            bail!("OpenAI expects a text task snapshot");
        };
        Ok(json!({
            "model": self.model,
            "instructions": instructions,
            "input": text,
            "store": false,
            "max_output_tokens": max_tokens,
            "text": { "format": {
                "type": "json_schema",
                "name": "cloud_advice",
                "strict": true,
                "schema": {
                    "type": "object",
                    "properties": {
                        "next_step": { "type": "string" },
                        "summary": { "type": "string" }
                    },
                    "required": ["next_step", "summary"],
                    "additionalProperties": false
                }
            }}
        }))
    }
}

#[async_trait]
impl Model for OpenAiModel {
    fn backend(&self) -> Backend {
        Backend::Cloud
    }

    fn name(&self) -> &str {
        &self.model
    }

    async fn complete(
        &self,
        instructions: &str,
        messages: &[Message],
        tools: &[ToolSchema],
        max_tokens: u32,
    ) -> Result<Reply> {
        if !tools.is_empty() {
            bail!("OpenAI escalation is advisory and does not execute tools");
        }
        let response = self.client.post(&self.endpoint)
            .bearer_auth(self.key.expose())
            .json(&self.request(instructions, messages, max_tokens)?)
            .send().await.context("sending OpenAI escalation")?
            .error_for_status().context("OpenAI escalation request failed")?;
        let body: Value = response.json().await.context("decoding OpenAI response")?;
        if body["status"] != "completed" {
            bail!("OpenAI did not complete the escalation");
        }
        let text = body["output"].as_array().into_iter().flatten()
            .filter(|item| item["type"] == "message")
            .filter_map(|item| item["content"].as_array()).flatten()
            .filter(|item| item["type"] == "output_text")
            .filter_map(|item| item["text"].as_str())
            .collect::<String>();
        if text.is_empty() {
            bail!("OpenAI returned no advice");
        }
        let usage: Usage = serde_json::from_value(body["usage"].clone())
            .context("decoding OpenAI token usage")?;
        Ok(Reply {
            content: vec![ContentBlock::Text { text }],
            stop_reason: StopReason::EndTurn,
            usage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::MockServer;

    #[tokio::test]
    async fn posts_stateless_request_and_reads_structured_advice() {
        let server = MockServer::start_async().await;
        let mock = server.mock_async(|when, then| {
            when.method("POST").path("/v1/responses")
                .header("authorization", "Bearer test-key")
                .json_body_partial(r#"{"store":false,"input":"snapshot","model":"test-model"}"#);
            then.status(200).json_body(json!({
                "status": "completed",
                "output": [
                    { "type": "reasoning" },
                    { "type": "message", "content": [
                        { "type": "output_text", "text": r#"{"next_step":"check","summary":"state"}"# }
                    ]}
                ],
                "usage": { "input_tokens": 12, "output_tokens": 4 }
            }));
        }).await;
        let mut model = OpenAiModel::new("test-model".into(), Secret::new("test-key".into())).unwrap();
        model.endpoint = server.url("/v1/responses");
        let messages = [Message::user_text("snapshot")];
        let request = model.request("plan", &messages, 256).unwrap();
        assert!(request.get("conversation").is_none());
        assert!(request.get("previous_response_id").is_none());

        let reply = model.complete("plan", &messages, &[], 256).await.unwrap();
        let [ContentBlock::Text { text }] = reply.content.as_slice() else { panic!("missing advice") };
        let advice: CloudAdvice = serde_json::from_str(text).unwrap();
        assert_eq!(advice.summary, "state");
        assert_eq!(reply.usage.input_tokens, 12);
        mock.assert_async().await;
    }
}
