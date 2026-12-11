use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};

/// Every loop limit and routing setting lives here (DESIGN §12). Missing keys
/// in the TOML file keep their defaults, at every level.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub interaction: Interaction,
    pub routing: Routing,
    pub local: LocalCfg,
    pub cloud: CloudCfg,
    pub budget: BudgetCfg,
    pub step: StepCfg,
    pub task: TaskCfg,
    pub plan: PlanCfg,
    pub compaction: CompactionCfg,
    pub tools: ToolsCfg,
    pub done_when: DoneWhenCfg,
    pub eval: EvalCfg,
}

impl Config {
    /// `None` returns the defaults. `Some(path)` reads that TOML file.
    pub fn load(path: Option<&Path>) -> anyhow::Result<Config> {
        match path {
            None => Ok(Config::default()),
            Some(p) => {
                let text = std::fs::read_to_string(p)
                    .with_context(|| format!("reading config {}", p.display()))?;
                toml::from_str(&text).with_context(|| format!("parsing config {}", p.display()))
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionMode {
    OneShot,
    Session,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutingMode {
    Split,
    CloudOnly,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Interaction {
    pub mode: InteractionMode,
}

impl Default for Interaction {
    fn default() -> Self {
        Interaction {
            mode: InteractionMode::OneShot,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Routing {
    pub mode: RoutingMode,
}

impl Default for Routing {
    fn default() -> Self {
        Routing {
            mode: RoutingMode::Split,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalCfg {
    pub model: String,
    pub context_window: u32,
    pub endpoint: String,
    /// Seconds Ollama keeps the model loaded after a call. `0` unloads at once,
    /// so nothing stays in memory between tasks. Negative keeps it loaded.
    pub keep_alive_secs: i64,
}

impl Default for LocalCfg {
    fn default() -> Self {
        LocalCfg {
            model: "qwen2.5-coder:14b".into(),
            context_window: 32768,
            endpoint: "http://localhost:11434".into(),
            keep_alive_secs: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CloudCfg {
    pub model: String,
}

impl Default for CloudCfg {
    fn default() -> Self {
        CloudCfg {
            model: "claude-sonnet-5-5".into(),
        }
    }
}

/// All three keys are required when a loop budget is written in TOML, so a
/// half-written budget fails instead of silently inheriting numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopBudget {
    pub turns: u32,
    pub tool_calls: u32,
    pub tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BudgetCfg {
    pub local_main: LoopBudget,
    pub local_step: LoopBudget,
    pub cloud: LoopBudget,
}

impl Default for BudgetCfg {
    fn default() -> Self {
        BudgetCfg {
            local_main: LoopBudget {
                turns: 30,
                tool_calls: 60,
                tokens: 600_000,
            },
            local_step: LoopBudget {
                turns: 15,
                tool_calls: 25,
                tokens: 300_000,
            },
            cloud: LoopBudget {
                turns: 8,
                tool_calls: 20,
                tokens: 200_000,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StepCfg {
    pub max_attempts: u32,
}

impl Default for StepCfg {
    fn default() -> Self {
        StepCfg { max_attempts: 3 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskCfg {
    pub max_replans: u32,
}

impl Default for TaskCfg {
    fn default() -> Self {
        TaskCfg { max_replans: 2 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanCfg {
    pub max_rejections: u32,
}

impl Default for PlanCfg {
    fn default() -> Self {
        PlanCfg { max_rejections: 2 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompactionCfg {
    pub threshold: f64,
}

impl Default for CompactionCfg {
    fn default() -> Self {
        CompactionCfg { threshold: 0.8 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolsCfg {
    pub read_file_max_lines: usize,
    pub run_command_max_output_kb: usize,
    pub run_command_timeout_secs: u64,
    pub run_command_allowlist: Vec<String>,
}

impl Default for ToolsCfg {
    fn default() -> Self {
        ToolsCfg {
            read_file_max_lines: 200,
            run_command_max_output_kb: 16,
            run_command_timeout_secs: 300,
            run_command_allowlist: vec![
                "cargo build".into(),
                "cargo check".into(),
                "cargo test".into(),
                "cargo clippy".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DoneWhenCfg {
    pub timeout_secs: u64,
}

impl Default for DoneWhenCfg {
    fn default() -> Self {
        DoneWhenCfg { timeout_secs: 300 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EvalCfg {
    pub runs_per_task: u32,
    /// Percent fewer cloud tokens than the baseline needed to count as substantial.
    pub saving_threshold: f64,
}

impl Default for EvalCfg {
    fn default() -> Self {
        EvalCfg {
            runs_per_task: 3,
            saving_threshold: 50.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_matches_spec() {
        let c = Config::default();
        assert_eq!(c.local.model, "qwen2.5-coder:14b");
        assert_eq!(c.local.context_window, 32768);
        assert_eq!(c.local.keep_alive_secs, 0);
        assert_eq!(c.step.max_attempts, 3);
        assert_eq!(c.task.max_replans, 2);
        assert_eq!(c.plan.max_rejections, 2);
        assert_eq!(c.compaction.threshold, 0.8);
        assert_eq!(c.routing.mode, RoutingMode::Split);
        assert_eq!(c.interaction.mode, InteractionMode::OneShot);
        assert_eq!(c.eval.runs_per_task, 3);
        assert_eq!(c.eval.saving_threshold, 50.0);
    }

    #[test]
    fn toml_overrides_defaults_and_missing_keys_keep_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("h.toml");
        std::fs::write(
            &p,
            "[local]\nmodel = \"qwen2.5-coder:32b\"\n\n[routing]\nmode = \"cloud_only\"\n",
        )
        .unwrap();
        let c = Config::load(Some(&p)).unwrap();
        assert_eq!(c.local.model, "qwen2.5-coder:32b");
        assert_eq!(c.local.context_window, 32768);
        assert_eq!(c.routing.mode, RoutingMode::CloudOnly);
        assert_eq!(c.step.max_attempts, 3);
    }

    #[test]
    fn overriding_one_loop_budget_keeps_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("h.toml");
        std::fs::write(
            &p,
            "[budget.local_main]\nturns = 5\ntool_calls = 6\ntokens = 1000\n",
        )
        .unwrap();
        let c = Config::load(Some(&p)).unwrap();
        assert_eq!(c.budget.local_main.turns, 5);
        assert_eq!(c.budget.cloud.turns, 8);
    }

    #[test]
    fn half_written_loop_budget_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("h.toml");
        std::fs::write(&p, "[budget.local_main]\nturns = 5\n").unwrap();
        assert!(Config::load(Some(&p)).is_err());
    }

    #[test]
    fn example_file_matches_defaults() {
        let c = Config::load(Some(Path::new("harness.example.toml"))).unwrap();
        assert_eq!(c, Config::default());
    }

    #[test]
    fn missing_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Config::load(Some(&dir.path().join("nope.toml"))).is_err());
    }

    #[test]
    fn no_path_returns_defaults() {
        assert_eq!(Config::load(None).unwrap(), Config::default());
    }
}
