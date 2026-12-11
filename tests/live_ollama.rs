use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use harness::agent_loop::LoopEvent;
use harness::config::Config;
use harness::model::ollama::OllamaModel;
use harness::task::{TaskRunner, TaskStatus};
use harness::tools::Confirm;
use tokio::process::Command;
use tokio::time::timeout;

#[tokio::test]
#[ignore = "requires a running Ollama server, a Qwen coder model, and JDK 11 or later"]
async fn qwen_prints_hello_world_in_java() -> Result<()> {
    let repo = tempfile::tempdir()?;
    let file = "HelloWorld.java";
    let source = repo.path().join(file);
    std::fs::write(
        &source,
        "public class HelloWorld {\n    public static void main(String[] args) {\n    }\n}\n",
    )?;

    let mut cfg = Config::default();
    if let Ok(model) = std::env::var("HARNESS_OLLAMA_MODEL") {
        cfg.local.model = model;
    }
    // A small context is enough for HelloWorld and reduces Ollama memory use.
    cfg.local.context_window = 4096;
    cfg.local.keep_alive_secs = 60;
    cfg.tools.run_command_allowlist.clear();
    let model = Box::new(OllamaModel::new(&cfg.local));
    println!("Using {} at {}", cfg.local.model, cfg.local.endpoint);

    let mut runner = TaskRunner::new(
        cfg,
        model,
        repo.path().canonicalize()?,
        repo.path().join("log.jsonl"),
        Confirm::Refuse,
    );
    let mut show_event = |event| {
        match event {
            LoopEvent::Text(text) => println!("[Qwen] {text}"),
            LoopEvent::ToolCall { name, summary, .. } => println!("[tool] {name} {summary}"),
            LoopEvent::ToolResult { name, is_error } => {
                let status = if is_error { "error" } else { "ok" };
                println!("[tool result] {name}: {status}");
            }
        }
        let _ = io::stdout().flush();
    };

    let summary = runner
        .run(
            "Read HelloWorld.java and edit only its main method to print exactly Hello, world! followed by a newline. Use edit_file to save the change. The test will run the program.",
            &mut show_event,
        )
        .await
        .context("running the live Ollama task")?;

    assert_eq!(summary.status, TaskStatus::Done);
    assert_eq!(summary.files_changed, vec![PathBuf::from(file)]);
    println!("--- {file} ---\n{}", std::fs::read_to_string(&source)?);

    let output = timeout(
        Duration::from_secs(30),
        Command::new("java")
            .arg(file)
            .current_dir(repo.path())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("timed out running HelloWorld.java")?
    .context("starting java; put JDK 11 or later on PATH")?;
    assert!(
        output.status.success(),
        "Java failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout)?.replace("\r\n", "\n");
    print!("[Java stdout] {stdout}");
    assert_eq!(stdout, "Hello, world!\n");
    Ok(())
}

