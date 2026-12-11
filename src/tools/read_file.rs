use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{safe_path, Tool, ToolCtx, ToolError};
use crate::model::ToolSchema;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadFileInput {
    /// Path relative to the repository root.
    pub path: String,
    /// 1-based line to start from. Defaults to 1.
    pub offset: Option<usize>,
    /// Maximum number of lines to return. Capped by the configured maximum.
    pub limit: Option<usize>,
}

pub struct ReadFile;

#[async_trait]
impl Tool for ReadFile {
    fn name(&self) -> &'static str {
        "read_file"
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: self.name().into(),
            description: "Read lines from a file in the repository. Output lines are numbered."
                .into(),
            input_schema: serde_json::to_value(schemars::schema_for!(ReadFileInput))
                .expect("schema serialises"),
        }
    }

    async fn call(&self, input: serde_json::Value, ctx: &ToolCtx) -> Result<String, ToolError> {
        let input: ReadFileInput = serde_json::from_value(input)?;
        let path = safe_path(&ctx.repo_root, &input.path)?;
        let text = std::fs::read_to_string(&path)
            .map_err(|e| ToolError(format!("cannot read {}: {e}", input.path)))?;

        let lines: Vec<&str> = text.lines().collect();
        let total = lines.len();
        let start = input.offset.unwrap_or(1).max(1);
        if start > total {
            return Ok(format!("[no lines: file has {total} lines]"));
        }

        let cap = ctx.cfg.read_file_max_lines;
        let wanted = input.limit.unwrap_or(cap).min(cap);
        let last = (start - 1 + wanted).min(total);

        let mut out = String::new();
        for (i, line) in lines[start - 1..last].iter().enumerate() {
            out.push_str(&format!("{}\t{}\n", start + i, line));
        }
        if last < total {
            out.push_str(&format!(
                "[truncated: showing lines {start}-{last} of {total}]"
            ));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ToolsCfg;
    use crate::tools::Confirm;
    use std::path::Path;

    fn ctx(root: &Path) -> ToolCtx {
        ToolCtx {
            repo_root: root.to_path_buf(),
            cfg: ToolsCfg {
                read_file_max_lines: 3,
                ..Default::default()
            },
            confirm: Confirm::Refuse,
        }
    }

    #[tokio::test]
    async fn reads_a_small_file_without_a_truncation_marker() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "a\nb\n").unwrap();
        let out = ReadFile
            .call(serde_json::json!({ "path": "a.txt" }), &ctx(dir.path()))
            .await
            .unwrap();
        assert_eq!(out, "1\ta\n2\tb\n");
    }

    #[tokio::test]
    async fn reads_with_offset_and_marks_truncation() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "l1\nl2\nl3\nl4\nl5\n").unwrap();
        let out = ReadFile
            .call(serde_json::json!({ "path": "a.txt", "offset": 2 }), &ctx(dir.path()))
            .await
            .unwrap();
        assert!(out.starts_with("2\tl2\n3\tl3\n4\tl4\n"));
        assert!(out.ends_with("[truncated: showing lines 2-4 of 5]"));
    }

    #[tokio::test]
    async fn refuses_path_outside_repo() {
        let dir = tempfile::tempdir().unwrap();
        let err = ReadFile
            .call(serde_json::json!({ "path": "../../etc/passwd" }), &ctx(dir.path()))
            .await
            .unwrap_err();
        assert!(err.0.contains("outside repository"));
    }

    #[tokio::test]
    async fn refuses_symlink_escaping_repo() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret"), dir.path().join("link"))
            .unwrap();
        let res = ReadFile
            .call(serde_json::json!({ "path": "link" }), &ctx(dir.path()))
            .await;
        assert!(res.is_err());
    }

    #[test]
    fn schema_comes_from_input_type() {
        let s = ReadFile.schema();
        assert_eq!(s.name, "read_file");
        assert!(s.input_schema["properties"]["path"].is_object());
    }
}
