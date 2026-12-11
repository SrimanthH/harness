use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;

use super::{safe_path, Tool, ToolCtx, ToolError};
use crate::model::ToolSchema;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct EditFileInput {
    /// Path relative to the repository root.
    pub path: String,
    /// Exact text to replace; it must occur exactly once. Empty creates a new file.
    pub old: String,
    /// Replacement text, or the full content of a new file.
    pub new: String,
}

pub struct EditFile;

#[async_trait]
impl Tool for EditFile {
    fn name(&self) -> &'static str {
        "edit_file"
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: self.name().into(),
            description: "Replace one exact occurrence of `old` with `new` in a file. \
                          With empty `old`, create the file with `new` as its content."
                .into(),
            input_schema: serde_json::to_value(schemars::schema_for!(EditFileInput))
                .expect("schema serialises"),
        }
    }

    async fn call(&self, input: serde_json::Value, ctx: &ToolCtx) -> Result<String, ToolError> {
        let input: EditFileInput = serde_json::from_value(input)?;
        let path = safe_path(&ctx.repo_root, &input.path)?;

        if input.old.is_empty() {
            if path.exists() {
                return Err(ToolError(format!(
                    "{} already exists; give the old text to edit it",
                    input.path
                )));
            }
            std::fs::write(&path, &input.new)
                .map_err(|e| ToolError(format!("cannot create {}: {e}", input.path)))?;
            return Ok(format!("created {}", input.path));
        }

        let content = std::fs::read_to_string(&path)
            .map_err(|e| ToolError(format!("cannot read {}: {e}", input.path)))?;
        match content.matches(&input.old).count() {
            1 => {}
            n => {
                return Err(ToolError(format!(
                    "found {n} matches for old text in {}; it must match exactly once",
                    input.path
                )))
            }
        }

        let updated = content.replacen(&input.old, &input.new, 1);
        std::fs::write(&path, updated)
            .map_err(|e| ToolError(format!("cannot write {}: {e}", input.path)))?;
        Ok(format!("edited {}", input.path))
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
            cfg: ToolsCfg::default(),
            confirm: Confirm::Refuse,
        }
    }

    #[tokio::test]
    async fn replaces_a_unique_match() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn a() {}\n").unwrap();
        let out = EditFile
            .call(
                serde_json::json!({ "path": "a.rs", "old": "a()", "new": "b()" }),
                &ctx(dir.path()),
            )
            .await
            .unwrap();
        assert_eq!(out, "edited a.rs");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.rs")).unwrap(),
            "fn b() {}\n"
        );
    }

    #[tokio::test]
    async fn errors_when_match_count_is_not_one() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "x x\n").unwrap();
        let twice = EditFile
            .call(
                serde_json::json!({ "path": "a.rs", "old": "x", "new": "y" }),
                &ctx(dir.path()),
            )
            .await
            .unwrap_err();
        assert!(twice.0.contains("2 matches"));

        let none = EditFile
            .call(
                serde_json::json!({ "path": "a.rs", "old": "zzz", "new": "y" }),
                &ctx(dir.path()),
            )
            .await
            .unwrap_err();
        assert!(none.0.contains("0 matches"));
    }

    #[tokio::test]
    async fn creates_a_file_when_old_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let out = EditFile
            .call(
                serde_json::json!({ "path": "new.rs", "old": "", "new": "fn main() {}\n" }),
                &ctx(dir.path()),
            )
            .await
            .unwrap();
        assert_eq!(out, "created new.rs");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("new.rs")).unwrap(),
            "fn main() {}\n"
        );
    }

    #[tokio::test]
    async fn refuses_to_create_over_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "x").unwrap();
        let err = EditFile
            .call(
                serde_json::json!({ "path": "a.rs", "old": "", "new": "y" }),
                &ctx(dir.path()),
            )
            .await
            .unwrap_err();
        assert!(err.0.contains("already exists"));
    }

    #[tokio::test]
    async fn refuses_write_outside_repo() {
        let dir = tempfile::tempdir().unwrap();
        let err = EditFile
            .call(
                serde_json::json!({ "path": "../x", "old": "", "new": "y" }),
                &ctx(dir.path()),
            )
            .await
            .unwrap_err();
        assert!(err.0.contains("outside repository"));
    }
}
