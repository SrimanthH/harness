use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;

use harness::agent_loop::LoopEvent;
use harness::config::Config;
use harness::model::ollama::OllamaModel;
use harness::model::openai::OpenAiModel;
use harness::secret::Secret;
use harness::task::{TaskRunner, TaskStatus, TaskSummary};
use harness::tools::Confirm;

/// Run one coding task on the local model.
#[derive(Parser)]
#[command(name = "harness")]
struct Cli {
    /// The task, in plain words.
    task: String,

    /// TOML config file. Defaults are used when omitted.
    #[arg(long)]
    config: Option<PathBuf>,

    /// Repository the task works in.
    #[arg(long, default_value = ".")]
    repo: PathBuf,

    /// Where to write the call log. Defaults to `.harness/log.jsonl` in the repo.
    #[arg(long)]
    log_file: Option<PathBuf>,

    /// Run commands outside the allowlist without asking.
    #[arg(long)]
    yes: bool,
    /// Send task context and recent tool output to OpenAI on local escalation.
    #[arg(long, value_name = "MODEL")]
    openai_model: Option<String>,
}

#[tokio::main]
async fn main() {
    let code = match run().await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("harness: {e:#}");
            1
        }
    };
    std::process::exit(code);
}

async fn run() -> Result<i32> {
    let cli = Cli::parse();
    let cfg = Config::load(cli.config.as_deref())?;
    let repo = cli.repo.canonicalize()?;
    let log_path = cli
        .log_file
        .unwrap_or_else(|| repo.join(".harness").join("log.jsonl"));
    let confirm = if cli.yes {
        Confirm::AutoApprove
    } else if std::io::stdin().is_terminal() {
        Confirm::Ask
    } else {
        Confirm::Refuse
    };

    let local = Box::new(OllamaModel::new(&cfg.local));
    let mut runner = TaskRunner::new(cfg, local, repo, log_path, confirm);
    if let Some(model) = cli.openai_model {
        runner = runner.with_cloud(Box::new(OpenAiModel::new(
            model, Secret::from_env("OPENAI_API_KEY")?,
        )?));
    }
    let summary = runner.run(&cli.task, &mut print_event).await?;
    print_summary(&summary);
    Ok(exit_code(&summary.status))
}

fn print_event(ev: LoopEvent) {
    match ev {
        LoopEvent::Text(text) => println!("{text}"),
        LoopEvent::ToolCall { name, summary, .. } => println!("▸ {name} {summary}"),
        LoopEvent::ToolResult { name, is_error: true } => println!("✗ {name}"),
        LoopEvent::ToolResult { .. } => {}
    }
}

fn print_summary(s: &TaskSummary) {
    let status = match &s.status {
        TaskStatus::Done => "done".to_string(),
        TaskStatus::EscalationRequested { reason } => format!("escalation requested: {reason}"),
        TaskStatus::CloudAdvice { reason, next_step, summary } => {
            format!("escalated: {reason}\nnext step: {next_step}\ncloud summary: {summary}")
        }
        TaskStatus::BudgetHit(kind) => format!("budget hit: {kind:?}"),
        TaskStatus::Failed(msg) => format!("failed: {msg}"),
    };
    let files = if s.files_changed.is_empty() {
        "none".to_string()
    } else {
        s.files_changed
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    println!();
    println!("status:       {status}");
    println!("files changed: {files}");
    println!("turns:        {}", s.turns);
    println!("local tokens: {}", s.local_tokens);
    println!("log:          {}", s.log_path.display());
}

fn exit_code(status: &TaskStatus) -> i32 {
    match status {
        TaskStatus::Done => 0,
        TaskStatus::EscalationRequested { .. } | TaskStatus::CloudAdvice { .. } => 2,
        TaskStatus::BudgetHit(_) => 3,
        TaskStatus::Failed(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness::agent_loop::BudgetKind;

    #[test]
    fn exit_code_per_status() {
        assert_eq!(exit_code(&TaskStatus::Done), 0);
        assert_eq!(
            exit_code(&TaskStatus::EscalationRequested { reason: "r".into() }),
            2
        );
        assert_eq!(exit_code(&TaskStatus::BudgetHit(BudgetKind::Turns)), 3);
        assert_eq!(exit_code(&TaskStatus::Failed("x".into())), 1);
    }
}
