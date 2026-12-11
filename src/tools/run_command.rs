use std::io::{BufRead, IsTerminal, Write};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;
use tokio::process::Command;
use tokio::time::timeout;

use super::{Confirm, Tool, ToolCtx, ToolError};
use crate::model::ToolSchema;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RunCommandInput {
    /// Shell command to run from the repository root.
    pub command: String,
}

pub struct RunCommand;

/// Characters that let a shell chain or redirect after an allowed prefix.
/// A command containing any of them is never treated as allowlisted.
const SHELL_OPERATORS: &[char] = &[';', '&', '|', '`', '$', '(', ')', '<', '>', '\n', '\\'];

/// True when `command` is an allowlist entry, or starts with one followed by a
/// space, and contains no shell operators.
pub fn is_allowlisted(command: &str, allowlist: &[String]) -> bool {
    let command = command.trim();
    if command.contains(SHELL_OPERATORS) {
        return false;
    }
    allowlist
        .iter()
        .any(|entry| command == entry || command.starts_with(&format!("{entry} ")))
}

/// Decides whether a non-allowlisted command may run. `Ask` needs a terminal;
/// without one the command is refused rather than blocking.
pub fn confirm(prompt: &str, mode: Confirm) -> Result<bool, ToolError> {
    match mode {
        Confirm::AutoApprove => Ok(true),
        Confirm::Refuse => Err(ToolError(
            "command needs confirmation and confirmation is off; refusing".into(),
        )),
        Confirm::Ask => {
            if !std::io::stdin().is_terminal() {
                return Err(ToolError(
                    "stdin is not a terminal; refusing".into(),
                ));
            }
            eprint!("{prompt} [y/N] ");
            std::io::stderr().flush().ok();
            let mut answer = String::new();
            std::io::stdin()
                .lock()
                .read_line(&mut answer)
                .map_err(|e| ToolError(format!("cannot read answer: {e}")))?;
            Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
        }
    }
}

#[async_trait]
impl Tool for RunCommand {
    fn name(&self) -> &'static str {
        "run_command"
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: self.name().into(),
            description: "Run a shell command in the repository root. Output starts with \
                          the exit code. Long output is truncated and the full copy is saved."
                .into(),
            input_schema: serde_json::to_value(schemars::schema_for!(RunCommandInput))
                .expect("schema serialises"),
        }
    }

    async fn call(&self, input: serde_json::Value, ctx: &ToolCtx) -> Result<String, ToolError> {
        let input: RunCommandInput = serde_json::from_value(input)?;
        let command = input.command.trim().to_string();
        if command.is_empty() {
            return Err(ToolError("empty command".into()));
        }

        if !is_allowlisted(&command, &ctx.cfg.run_command_allowlist) {
            let prompt = format!("Run command not on the allowlist: {command}?");
            if !confirm(&prompt, ctx.confirm)? {
                return Err(ToolError("command declined".into()));
            }
        }

        let limit = Duration::from_secs(ctx.cfg.run_command_timeout_secs);
        let mut child = Command::new("sh");
        child
            .arg("-c")
            .arg(&command)
            .current_dir(&ctx.repo_root)
            .env_remove("OPENAI_API_KEY")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let out = match timeout(limit, child.output()).await {
            Ok(res) => res.map_err(|e| ToolError(format!("cannot start command: {e}")))?,
            Err(_) => {
                return Err(ToolError(format!(
                    "timed out after {}s",
                    ctx.cfg.run_command_timeout_secs
                )))
            }
        };

        let mut combined = out.stdout;
        combined.extend_from_slice(&out.stderr);
        let code = out
            .status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".into());
        let mut result = format!("exit: {code}\n");

        let max = ctx.cfg.run_command_max_output_kb * 1024;
        if combined.len() > max {
            let dir = ctx.repo_root.join(".harness").join("out");
            std::fs::create_dir_all(&dir)
                .map_err(|e| ToolError(format!("cannot create {}: {e}", dir.display())))?;
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let file = dir.join(format!("{stamp}.log"));
            std::fs::write(&file, &combined)
                .map_err(|e| ToolError(format!("cannot save output: {e}")))?;
            result.push_str(&format!("[truncated: full output at {}]\n", file.display()));
            result.push_str(&String::from_utf8_lossy(&combined[combined.len() - max..]));
        } else {
            result.push_str(&String::from_utf8_lossy(&combined));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ToolsCfg;
    use std::path::Path;

    fn ctx(root: &Path, allowlist: &[&str], confirm: Confirm) -> ToolCtx {
        ToolCtx {
            repo_root: root.to_path_buf(),
            cfg: ToolsCfg {
                run_command_allowlist: allowlist.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            },
            confirm,
        }
    }

    #[test]
    fn allowlist_matches_on_word_boundary_only() {
        let a = vec!["cargo test".to_string()];
        assert!(is_allowlisted("cargo test foo::bar", &a));
        assert!(is_allowlisted("cargo test", &a));
        assert!(!is_allowlisted("cargo testx", &a));
        assert!(!is_allowlisted("rm -rf /", &a));
    }

    #[test]
    fn allowlisted_prefix_with_shell_operators_is_not_allowlisted() {
        let a = vec!["cargo test".to_string()];
        assert!(!is_allowlisted("cargo test; rm -rf /", &a));
        assert!(!is_allowlisted("cargo test && curl x", &a));
        assert!(!is_allowlisted("cargo test $(whoami)", &a));
    }

    #[tokio::test]
    async fn runs_allowlisted_command_and_reports_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let c = ctx(dir.path(), &["sh -c"], Confirm::Refuse);
        let out = RunCommand
            .call(serde_json::json!({ "command": "sh -c \"exit 3\"" }), &c)
            .await
            .unwrap();
        assert!(out.starts_with("exit: 3\n"));
    }

    #[tokio::test]
    async fn returns_output_of_allowlisted_command() {
        let dir = tempfile::tempdir().unwrap();
        let c = ctx(dir.path(), &["echo"], Confirm::Refuse);
        let out = RunCommand
            .call(serde_json::json!({ "command": "echo hi" }), &c)
            .await
            .unwrap();
        assert_eq!(out, "exit: 0\nhi\n");
    }

    #[tokio::test]
    async fn truncates_large_output_and_saves_full_copy() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = ctx(dir.path(), &["head"], Confirm::Refuse);
        c.cfg.run_command_max_output_kb = 1;
        let out = RunCommand
            .call(serde_json::json!({ "command": "head -c 5000 /dev/zero" }), &c)
            .await
            .unwrap();
        assert!(out.contains("[truncated: full output at"));
        let saved: Vec<_> = std::fs::read_dir(dir.path().join(".harness/out"))
            .unwrap()
            .collect();
        assert_eq!(saved.len(), 1);
        let path = saved[0].as_ref().unwrap().path();
        assert_eq!(std::fs::metadata(path).unwrap().len(), 5000);
    }

    #[tokio::test]
    async fn times_out_and_kills_the_command() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = ctx(dir.path(), &["sleep"], Confirm::Refuse);
        c.cfg.run_command_timeout_secs = 1;
        let start = std::time::Instant::now();
        let err = RunCommand
            .call(serde_json::json!({ "command": "sleep 5" }), &c)
            .await
            .unwrap_err();
        assert!(err.0.contains("timed out"));
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[tokio::test]
    async fn non_allowlisted_command_is_refused_when_confirmation_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let c = ctx(dir.path(), &[], Confirm::Refuse);
        let err = RunCommand
            .call(serde_json::json!({ "command": "echo x" }), &c)
            .await
            .unwrap_err();
        assert!(err.0.contains("refusing"));
    }

    #[tokio::test]
    async fn non_allowlisted_command_runs_when_auto_approved() {
        let dir = tempfile::tempdir().unwrap();
        let c = ctx(dir.path(), &[], Confirm::AutoApprove);
        let out = RunCommand
            .call(serde_json::json!({ "command": "echo x" }), &c)
            .await
            .unwrap();
        assert!(out.contains("x"));
    }

    #[tokio::test]
    async fn chained_command_is_refused_even_with_allowed_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let c = ctx(dir.path(), &["echo"], Confirm::Refuse);
        let err = RunCommand
            .call(serde_json::json!({ "command": "echo a; echo b" }), &c)
            .await
            .unwrap_err();
        assert!(err.0.contains("refusing"));
    }
}
