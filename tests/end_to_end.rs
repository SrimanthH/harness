use std::path::PathBuf;

use harness::agent_loop::BudgetKind;
use harness::config::Config;
use harness::message::{ContentBlock, Reply, StopReason, Usage};
use harness::model::fake::FakeModel;
use harness::model::Backend;
use harness::task::{TaskRunner, TaskStatus};
use harness::tools::Confirm;

fn text_reply(text: &str) -> Reply {
    Reply {
        content: vec![ContentBlock::Text { text: text.into() }],
        stop_reason: StopReason::EndTurn,
        usage: Usage { input_tokens: 1, output_tokens: 1 },
    }
}

fn tool_reply(name: &str, input: serde_json::Value) -> Reply {
    Reply {
        content: vec![ContentBlock::ToolUse {
            id: "t".into(),
            name: name.into(),
            input,
        }],
        stop_reason: StopReason::ToolUse,
        usage: Usage { input_tokens: 1, output_tokens: 1 },
    }
}

fn repo_with_file() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    dir
}

fn runner(cfg: Config, model: FakeModel, repo: &std::path::Path) -> TaskRunner {
    TaskRunner::new(
        cfg,
        Box::new(model),
        repo.to_path_buf(),
        repo.join("log.jsonl"),
        Confirm::Refuse,
    )
}

#[tokio::test]
async fn local_task_edits_file_and_finishes() {
    let dir = repo_with_file();
    let model = FakeModel::new(
        Backend::Local,
        vec![
            Ok(tool_reply("read_file", serde_json::json!({ "path": "a.txt" }))),
            Ok(tool_reply(
                "edit_file",
                serde_json::json!({ "path": "a.txt", "old": "hello", "new": "bye" }),
            )),
            Ok(text_reply("done")),
        ],
    );
    let mut r = runner(Config::default(), model, dir.path());
    let summary = r.run("say bye", &mut |_| {}).await.unwrap();

    assert_eq!(summary.status, TaskStatus::Done);
    assert_eq!(summary.files_changed, vec![PathBuf::from("a.txt")]);
    assert_eq!(summary.turns, 3);
    assert_eq!(summary.local_tokens, 6);
    assert_eq!(std::fs::read_to_string(dir.path().join("a.txt")).unwrap(), "bye\n");
    let log = std::fs::read_to_string(dir.path().join("log.jsonl")).unwrap();
    assert_eq!(log.lines().count(), 3);
}

#[tokio::test]
async fn failed_edit_is_not_reported_as_changed() {
    let dir = repo_with_file();
    let model = FakeModel::new(
        Backend::Local,
        vec![
            Ok(tool_reply(
                "edit_file",
                serde_json::json!({ "path": "a.txt", "old": "missing", "new": "x" }),
            )),
            Ok(text_reply("gave up")),
        ],
    );
    let mut r = runner(Config::default(), model, dir.path());
    let summary = r.run("edit", &mut |_| {}).await.unwrap();

    assert_eq!(summary.status, TaskStatus::Done);
    assert!(summary.files_changed.is_empty());
    assert_eq!(std::fs::read_to_string(dir.path().join("a.txt")).unwrap(), "hello\n");
}

#[tokio::test]
async fn escalation_stops_the_run_with_its_reason() {
    let dir = repo_with_file();
    let model = FakeModel::new(
        Backend::Local,
        vec![Ok(tool_reply(
            "escalate",
            serde_json::json!({ "reason": "needs migration" }),
        ))],
    );
    let mut r = runner(Config::default(), model, dir.path());
    let summary = r.run("migrate the schema", &mut |_| {}).await.unwrap();

    assert_eq!(
        summary.status,
        TaskStatus::EscalationRequested { reason: "needs migration".into() }
    );
    assert!(summary.files_changed.is_empty());
}

#[tokio::test]
async fn turn_budget_ends_the_run() {
    let dir = repo_with_file();
    let model = FakeModel::new(
        Backend::Local,
        vec![
            Ok(tool_reply("read_file", serde_json::json!({ "path": "a.txt" }))),
            Ok(text_reply("never reached")),
        ],
    );
    let mut cfg = Config::default();
    cfg.budget.local_main.turns = 1;
    let mut r = runner(cfg, model, dir.path());
    let summary = r.run("read it", &mut |_| {}).await.unwrap();

    assert_eq!(summary.status, TaskStatus::BudgetHit(BudgetKind::Turns));
    assert_eq!(summary.turns, 1);
}
