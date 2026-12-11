pub mod edit_file;
pub mod read_file;
pub mod routing;
pub mod run_command;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use async_trait::async_trait;

use crate::config::ToolsCfg;
use crate::model::ToolSchema;

/// How a command outside the allowlist is handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    /// `--yes`: run without asking.
    AutoApprove,
    /// Ask on the terminal. Refused if stdin is not a terminal.
    Ask,
    /// Never run. Used by tests and any non-interactive caller.
    Refuse,
}

pub struct ToolCtx {
    pub repo_root: PathBuf,
    pub cfg: ToolsCfg,
    pub confirm: Confirm,
}

/// A tool failure. It becomes a `tool_result` with `is_error: true`, so the
/// model sees the reason and can continue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError(pub String);

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<serde_json::Error> for ToolError {
    fn from(e: serde_json::Error) -> Self {
        ToolError(format!("invalid input: {e}"))
    }
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    /// Built from the tool's input type with `schemars`, so it cannot drift.
    fn schema(&self) -> ToolSchema;
    async fn call(&self, input: serde_json::Value, ctx: &ToolCtx) -> Result<String, ToolError>;
}

/// Tools keyed by name. A `BTreeMap` keeps the schema order stable, which
/// keeps prompts and logs reproducible.
pub struct ToolRegistry {
    tools: BTreeMap<&'static str, Box<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> ToolRegistry {
        ToolRegistry {
            tools: BTreeMap::new(),
        }
    }

    pub fn register(&mut self, tool: Box<dyn Tool>) {
        self.tools.insert(tool.name(), tool);
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools.get(name).map(|t| t.as_ref())
    }

    pub fn schemas(&self) -> Vec<ToolSchema> {
        self.tools.values().map(|t| t.schema()).collect()
    }
}

impl Default for ToolRegistry {
    fn default() -> Self {
        ToolRegistry::new()
    }
}

/// Resolves `requested` inside `repo_root` and refuses anything that ends up
/// outside it, including through `..`, absolute paths and symlinks.
pub fn safe_path(repo_root: &Path, requested: &str) -> Result<PathBuf, ToolError> {
    let outside = || ToolError(format!("path is outside repository: {requested}"));
    let root = repo_root
        .canonicalize()
        .map_err(|e| ToolError(format!("repository root: {e}")))?;
    let joined = root.join(requested);
    let resolved = if joined.exists() {
        joined
            .canonicalize()
            .map_err(|e| ToolError(format!("cannot resolve {requested}: {e}")))?
    } else {
        let parent = joined.parent().ok_or_else(outside)?;
        let name = joined.file_name().ok_or_else(outside)?;
        parent
            .canonicalize()
            .map_err(|e| ToolError(format!("cannot resolve {requested}: {e}")))?
            .join(name)
    };
    if resolved.starts_with(&root) {
        Ok(resolved)
    } else {
        Err(outside())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::edit_file::EditFile;
    use crate::tools::read_file::ReadFile;
    use crate::tools::run_command::RunCommand;

    #[test]
    fn registry_lists_schemas_in_name_order() {
        let mut r = ToolRegistry::new();
        r.register(Box::new(RunCommand));
        r.register(Box::new(ReadFile));
        r.register(Box::new(EditFile));
        let names: Vec<String> = r.schemas().into_iter().map(|s| s.name).collect();
        assert_eq!(names, vec!["edit_file", "read_file", "run_command"]);
        assert!(r.get("read_file").is_some());
        assert!(r.get("nope").is_none());
    }

    #[test]
    fn safe_path_accepts_a_file_inside_the_repo() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();
        assert!(safe_path(dir.path(), "a.txt").is_ok());
    }
}
