use crate::message::{ContentBlock, Message, Role};

/// Rough pre-call size: characters divided by 4, rounded up. The model's
/// reported usage replaces this estimate once a reply arrives.
pub fn estimate_tokens(messages: &[Message]) -> u32 {
    let chars: usize = messages
        .iter()
        .flat_map(|m| m.content.iter())
        .map(block_chars)
        .sum();
    chars.div_ceil(4) as u32
}

fn block_chars(block: &ContentBlock) -> usize {
    match block {
        ContentBlock::Text { text } => text.chars().count(),
        ContentBlock::ToolUse { name, input, .. } => {
            name.chars().count() + input.to_string().chars().count()
        }
        ContentBlock::ToolResult { content, .. } => content.chars().count(),
    }
}

/// True when the history has reached `threshold` (a fraction, e.g. 0.8) of
/// the context window.
pub fn needs_compaction(tokens: u32, window: u32, threshold: f64) -> bool {
    tokens as f64 >= window as f64 * threshold
}

/// The fixed request sent to the model asking it to summarise the history.
pub fn compaction_prompt(history: &[Message]) -> Message {
    let transcript = history
        .iter()
        .map(|m| {
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            let body = m
                .content
                .iter()
                .map(render_block)
                .collect::<Vec<_>>()
                .join("\n");
            format!("{role}: {body}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    Message::user_text(&format!(
        "Summarise the work so far for a coding agent that will continue it. \
         Keep the task, decisions made, files changed, errors seen, and what is \
         left to do. Be brief.\n\n---\n{transcript}"
    ))
}

fn render_block(block: &ContentBlock) -> String {
    match block {
        ContentBlock::Text { text } => text.clone(),
        ContentBlock::ToolUse { name, input, .. } => format!("tool call {name} {input}"),
        ContentBlock::ToolResult {
            content, is_error, ..
        } => {
            let tag = if *is_error { "tool error" } else { "tool result" };
            format!("{tag}: {content}")
        }
    }
}

/// Replaces everything before the last `keep_last` messages with `summary`.
/// Returns the history unchanged when there is nothing to compact.
///
/// The kept tail never starts with a tool result whose tool call was cut off,
/// because the API rejects that. The split moves earlier when needed.
pub fn compact(history: &[Message], summary: &str, keep_last: usize) -> Vec<Message> {
    if keep_last >= history.len() {
        return history.to_vec();
    }
    let mut start = history.len() - keep_last;
    while start > 0 && has_tool_result(&history[start]) {
        start -= 1;
    }
    let mut out = vec![Message::user_text(&format!(
        "Summary of the work so far:\n{summary}"
    ))];
    out.extend_from_slice(&history[start..]);
    out
}

fn has_tool_result(message: &Message) -> bool {
    message
        .content
        .iter()
        .any(|b| matches!(b, ContentBlock::ToolResult { .. }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::Message;

    fn text(role: Role, s: &str) -> Message {
        Message {
            role,
            content: vec![ContentBlock::Text { text: s.into() }],
        }
    }

    fn tool_use(id: &str) -> Message {
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::ToolUse {
                id: id.into(),
                name: "read_file".into(),
                input: serde_json::json!({ "path": "a.rs" }),
            }],
        }
    }

    fn tool_result(id: &str) -> Message {
        Message {
            role: Role::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: id.into(),
                content: "1\tfn a() {}".into(),
                is_error: false,
            }],
        }
    }

    #[test]
    fn estimate_is_zero_for_empty_and_grows_with_content() {
        assert_eq!(estimate_tokens(&[]), 0);
        let short = vec![text(Role::User, "hi")];
        let long = vec![text(Role::User, &"x".repeat(400))];
        assert!(estimate_tokens(&long) > estimate_tokens(&short));
        assert_eq!(estimate_tokens(&long), 100);
    }

    #[test]
    fn compaction_fires_exactly_at_threshold() {
        // 32768 * 0.8 = 26214.4
        assert!(!needs_compaction(26214, 32768, 0.8));
        assert!(needs_compaction(26215, 32768, 0.8));
    }

    #[test]
    fn compact_keeps_last_messages_verbatim_behind_a_summary() {
        let history = vec![
            text(Role::User, "task"),
            text(Role::Assistant, "a"),
            text(Role::User, "b"),
            text(Role::Assistant, "c"),
            text(Role::User, "d"),
            text(Role::Assistant, "e"),
        ];
        let out = compact(&history, "did a and b", 2);
        assert_eq!(out.len(), 3);
        assert!(matches!(&out[0].content[0], ContentBlock::Text { text } if text.contains("did a and b")));
        assert_eq!(out[1..], history[4..]);
    }

    #[test]
    fn compact_does_not_orphan_a_tool_result() {
        let history = vec![
            text(Role::User, "task"),
            tool_use("t1"),
            tool_result("t1"),
            text(Role::Assistant, "done"),
            text(Role::User, "more"),
        ];
        // keep_last = 3 would start at the tool result; the split moves back to the tool call.
        let out = compact(&history, "s", 3);
        assert_eq!(out[1], history[1]);
        assert_eq!(out[2], history[2]);
    }

    #[test]
    fn compact_is_a_no_op_when_history_is_short() {
        let history = vec![text(Role::User, "task")];
        assert_eq!(compact(&history, "s", 4), history);
    }

    #[test]
    fn compaction_prompt_contains_the_whole_history() {
        let history = vec![tool_use("t1"), tool_result("t1")];
        let prompt = compaction_prompt(&history);
        let body = match &prompt.content[0] {
            ContentBlock::Text { text } => text.clone(),
            _ => panic!("expected text"),
        };
        assert!(body.contains("tool call read_file"));
        assert!(body.contains("tool result: 1\tfn a() {}"));
    }
}
