use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::agent_loop::{AgentLoop, BudgetKind, LoopEvent, LoopExit, LoopMeta, LoopSettings};
use crate::cloud::CloudContext;
use crate::config::Config;
use crate::log::{Log, LogEntry};
use crate::memory::TaskMemory;
use crate::message::Message;
use crate::model::Model;
use crate::tools::edit_file::EditFile;
use crate::tools::read_file::ReadFile;
use crate::tools::routing::escalate_schema;
use crate::tools::run_command::RunCommand;
use crate::tools::{Confirm, ToolCtx, ToolRegistry};

pub const LOCAL_SYSTEM_PROMPT: &str = "You are a coding agent working inside one repository. \
Choose a routing tier before editing.\n\
Local: Read repository files, draft code, or make small edits within one module. \
Read before editing, keep changes minimal, and use only permitted commands. \
If you cannot run a check, say what is needed to verify the work.\n\
Escalate: Production database migrations, changes to payment or authentication behavior, \
shared contracts across services, and architectural changes. For these tasks, call `escalate` \
with a short reason before planning or editing.\n\
Unclear: Read enough to determine scope. If still unclear, ask a focused question or call `escalate` \
with the unresolved issue. When local work is complete, summarize it briefly.";

#[derive(Debug, Clone, PartialEq)]
pub enum TaskStatus {
    Done,
    EscalationRequested { reason: String },
    CloudAdvice { reason: String, next_step: String, summary: String },
    BudgetHit(BudgetKind),
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct TaskSummary {
    pub status: TaskStatus,
    pub files_changed: Vec<PathBuf>,
    pub turns: u32,
    pub local_tokens: u32,
    pub log_path: PathBuf,
}

/// Runs one task on the local model, with optional cloud advice on escalation.
pub struct TaskRunner {
    cfg: Config,
    local: Box<dyn Model>,
    cloud: Option<Box<dyn Model>>,
    repo_root: PathBuf,
    log_path: PathBuf,
    confirm: Confirm,
}

impl TaskRunner {
    pub fn new(
        cfg: Config,
        local: Box<dyn Model>,
        repo_root: PathBuf,
        log_path: PathBuf,
        confirm: Confirm,
    ) -> TaskRunner {
        TaskRunner {
            cfg,
            local,
            cloud: None,
            repo_root,
            log_path,
            confirm,
        }
    }

    pub fn with_cloud(mut self, cloud: Box<dyn Model>) -> Self {
        self.cloud = Some(cloud);
        self
    }

    pub async fn run(
        &mut self,
        task: &str,
        on_event: &mut dyn FnMut(LoopEvent),
    ) -> anyhow::Result<TaskSummary> {
        let log = Log::open(&self.log_path)?;
        let registry = local_registry();
        let ctx = ToolCtx {
            repo_root: self.repo_root.clone(),
            cfg: self.cfg.tools.clone(),
            confirm: self.confirm,
        };
        let mut memory = TaskMemory::new(task);
        let system = format!("{LOCAL_SYSTEM_PROMPT}\n\n{}", memory.render());
        let settings = LoopSettings::new(self.cfg.budget.local_main, &self.cfg, vec![escalate_schema()]);
        let task_id = new_task_id();
        let meta = LoopMeta {
            task_id: task_id.clone(),
            step_id: None,
            attempt: 0,
        };

        let mut agent = AgentLoop::new(
            self.local.as_ref(),
            &registry,
            &ctx,
            &log,
            meta,
            system,
            settings,
        );

        // An edit counts as a changed file only when its tool result is a success.
        // Calls and results arrive in order, so the last edit path is the one that
        // the next result belongs to.
        let mut pending_edit: Option<PathBuf> = None;
        let exit = {
            let mut on_tool = |ev: LoopEvent| {
                match &ev {
                    LoopEvent::ToolCall { name, input, .. } if name == "edit_file" => {
                        pending_edit = input.get("path").and_then(Value::as_str).map(PathBuf::from);
                    }
                    LoopEvent::ToolResult { name, is_error: false } if name == "edit_file" => {
                        if let Some(path) = pending_edit.take() {
                            memory.record_file_changed(path);
                        }
                    }
                    _ => {}
                }
                on_event(ev);
            };
            agent.run(Message::user_text(task), &mut on_tool).await?
        };

        let files_changed: Vec<_> = memory.files_changed().iter().cloned().collect();
        let mut cloud_context = CloudContext::default();
        let status = match exit {
            LoopExit::EndTurn { .. } => TaskStatus::Done,
            LoopExit::Escalate(e) => match &self.cloud {
                Some(cloud) => match cloud_context.advise(
                    cloud.as_ref(), task, &files_changed, &e, agent.history(),
                    self.cfg.budget.cloud.tokens.min(8192),
                ).await {
                    Ok((advice, usage)) => {
                        log.write(&LogEntry {
                            ts: SystemTime::now().duration_since(UNIX_EPOCH)
                                .unwrap_or_default().as_secs().to_string(),
                            task_id,
                            step_id: None,
                            attempt: 0,
                            model: cloud.name().into(),
                            backend: cloud.backend(),
                            input_tokens: usage.input_tokens,
                            output_tokens: usage.output_tokens,
                            tool_calls: Vec::new(),
                            done_when_passed: None,
                            escalated: true,
                            cost_usd: 0.0,
                        })?;
                        TaskStatus::CloudAdvice {
                            reason: e.reason,
                            next_step: advice.next_step,
                            summary: advice.summary,
                        }
                    }
                    Err(error) => TaskStatus::Failed(format!("cloud escalation failed: {error:#}")),
                },
                None => TaskStatus::EscalationRequested { reason: e.reason },
            },
            LoopExit::BudgetHit(kind) => TaskStatus::BudgetHit(kind),
            LoopExit::Report(_) => TaskStatus::Failed("report called outside a delegated step".into()),
            LoopExit::Delegate(_) => TaskStatus::Failed("delegate is not supported yet".into()),
        };

        Ok(TaskSummary {
            status,
            files_changed,
            turns: agent.turns(),
            local_tokens: agent.tokens(),
            log_path: self.log_path.clone(),
        })
    }
}

pub fn local_registry() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    registry.register(Box::new(ReadFile));
    registry.register(Box::new(EditFile));
    registry.register(Box::new(RunCommand));
    registry
}

fn new_task_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("task-{nanos}")
}
