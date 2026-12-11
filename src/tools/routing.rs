use schemars::JsonSchema;
use serde::Deserialize;

use crate::model::ToolSchema;

/// Names the harness recognises as routing calls. They are never executed as
/// tools; the agent loop returns them to the caller as an exit.
pub const ESCALATE: &str = "escalate";
pub const DELEGATE: &str = "delegate";
pub const REPORT: &str = "report";

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct EscalateInput {
    /// Why this task is beyond the local model.
    pub reason: String,
    /// What was tried and what is suspected, if anything.
    pub hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
pub struct ReportInput {
    /// Whether the local model believes the step's `done_when` passes.
    pub success: bool,
    /// The changes made in this attempt.
    pub diff: String,
    /// The last command output seen.
    pub output: String,
}

pub fn escalate_schema() -> ToolSchema {
    ToolSchema {
        name: ESCALATE.into(),
        description: "Hand the task to the stronger model. Use when the task needs a \
                      migration, touches payments or authentication, spans several \
                      services, or you do not understand it after reading the code."
            .into(),
        input_schema: serde_json::to_value(schemars::schema_for!(EscalateInput))
            .expect("schema serialises"),
    }
}

pub fn report_schema() -> ToolSchema {
    ToolSchema {
        name: REPORT.into(),
        description: "Finish the current step. Set success to true only if the step's \
                      done_when command passes."
            .into(),
        input_schema: serde_json::to_value(schemars::schema_for!(ReportInput))
            .expect("schema serialises"),
    }
}
