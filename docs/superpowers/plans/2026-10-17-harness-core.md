# Harness Core (Plan A) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A one-shot CLI that runs one coding task end to end on the local model, with a `Model` trait, three truncating tools, a per-call JSON log, and an agent loop tested entirely without network calls (spec milestones 1–5).

**Architecture:** `AgentLoop` is the only thing that talks to a `Model`; it executes ordinary tools and returns routing tools (`escalate`, `report`) as a `LoopExit` value instead of executing them. `TaskRunner` owns the loop; in this plan it handles only the local path and stops with a clear status on `Escalate` (Plan B adds the cloud). All backends sit behind one trait so every test uses `FakeModel`.

**Tech Stack:** Rust 2021, `tokio`, `reqwest`, `serde`/`serde_json`, `schemars`, `async-trait`, `clap`, `toml`, `anyhow`, `thiserror`; dev: `httpmock`, `tempfile`.

**Spec:** `docs/superpowers/specs/2026-10-17-harness-design.md`

**Owner's rules that override this plan's defaults:**
- The implementer never runs tests. Every "Run" step is executed by the owner, who reports the output; the implementer waits for it. `cargo build` / `cargo check` are allowed.
- The implementer never commits. Every "Commit" step means: stop, list the files touched, and hand off; the owner commits.
- No code or file change before the owner has said "yes" to the described change.

## Global Constraints

- Language: Rust 2021 edition. Async runtime: `tokio` (spec §11).
- Local backend talks to Ollama's HTTP API; default model `qwen2.5-coder:14b`, context window 32768 (spec §12).
- Endpoints fixed in code/config; the model never supplies a URL (spec §10).
- File paths canonicalised and must stay inside the repository (spec §10).
- `run_command` allowlist is prefix-matched; non-matching commands need stdin confirmation; if stdin is not a terminal the action is refused (spec §4a, §10).
- Secrets from environment only; never in prompts or logs; `Debug` output redacted (spec §10, §11).
- Tool output is data, never instructions; never placed in the system role (spec §10).
- One JSON line per model call with the fields in spec §9.
- The loop decides by structure only: `stop_reason` and tool name (spec §4).
- Every loop limit is a config value (spec §12).

## Review Focus

1. A `tool_use` block whose `input` is not valid JSON for the tool's schema, from a 14B model. Expected: a `tool_result` with `is_error: true` and the parse error, the loop continues. Pinned in Task 9.
2. `read_file` on a path that resolves outside the repo via `..` or a symlink. Expected: refused with an error result, never read. Pinned in Task 6.
3. `run_command` output larger than the cap, or a command that never exits. Expected: truncated with a note and the full output's file path; a timeout ends the command and is reported as an error result. Pinned in Task 8.
4. The Ollama server returns a reply with no `tool_calls` and no content, or an HTTP error. Expected: an `Err` from `complete`, surfaced as the run's failure status, never a panic. Pinned in Task 10.
5. A run that hits `budget.local_main.turns`. Expected: exit with `BudgetHit`, the summary printed, exit code non-zero. Pinned in Task 9 and Task 11.

---

## File structure

```
Cargo.toml
harness.example.toml
src/
  main.rs          CLI (clap), load config, run TaskRunner, print summary, exit code
  config.rs        Config and sub-structs, TOML + env loading, defaults from spec §12
  message.rs       ContentBlock, Message, Role, StopReason, Usage, Reply
  secret.rs        Secret<T> with redacted Debug
  log.rs           Log: JSON-lines writer, LogEntry
  model/mod.rs     Model trait, Backend enum, ToolSchema
  model/fake.rs    FakeModel: scripted replies
  model/ollama.rs  OllamaModel: HTTP client
  tools/mod.rs     Tool trait, ToolRegistry, ToolCtx, path safety helper
  tools/read_file.rs
  tools/edit_file.rs
  tools/run_command.rs
  tools/routing.rs  EscalateInput, ReportInput schemas (no execution)
  agent_loop.rs    AgentLoop, Budget, LoopExit
  task.rs          TaskRunner, TaskSummary, TaskStatus
tests/
  end_to_end.rs    TaskRunner with FakeModel on a temp repo
```

---

### Task 1: Project scaffold and config

**Files:**
- Create: `Cargo.toml`, `src/main.rs` (stub), `src/config.rs`, `harness.example.toml`
- Test: `src/config.rs` (unit tests module)

**Interfaces:**
- Produces:
  ```rust
  pub struct Config { pub interaction: Interaction, pub local: LocalCfg, pub routing: Routing,
                      pub budget: BudgetCfg, pub tools: ToolsCfg, pub compaction: CompactionCfg,
                      pub step: StepCfg, pub task: TaskCfg, pub plan: PlanCfg, pub done_when: DoneWhenCfg }
  pub struct LocalCfg { pub model: String, pub context_window: u32, pub endpoint: String }
  pub struct LoopBudget { pub turns: u32, pub tool_calls: u32, pub tokens: u32 }
  pub struct BudgetCfg { pub local_main: LoopBudget, pub local_step: LoopBudget, pub cloud: LoopBudget }
  pub struct ToolsCfg { pub read_file_max_lines: usize, pub run_command_max_output_kb: usize,
                        pub run_command_allowlist: Vec<String>, pub run_command_timeout_secs: u64 }
  impl Config { pub fn load(path: Option<&Path>) -> anyhow::Result<Config>; }
  impl Default for Config
  ```
- Defaults (spec §12): `local.model = "qwen2.5-coder:14b"`, `local.context_window = 32768`, `local.endpoint = "http://localhost:11434"`, `routing.mode = "split"`, `interaction.mode = "one_shot"`, `step.max_attempts = 3`, `task.max_replans = 2`, `plan.max_rejections = 2`, `compaction.threshold = 0.8`. Builder's call, recorded here: `budget.local_main = {turns: 40, tool_calls: 60, tokens: 200_000}`, `budget.local_step = {turns: 20, tool_calls: 30, tokens: 80_000}`, `budget.cloud = {turns: 10, tool_calls: 20, tokens: 100_000}`, `tools.read_file_max_lines = 200`, `tools.run_command_max_output_kb = 16`, `tools.run_command_timeout_secs = 300`, `tools.run_command_allowlist = ["cargo build", "cargo check", "cargo test", "cargo clippy"]`.

- [ ] **Step 1: Write the failing tests** in `src/config.rs`

```rust
#[test]
fn default_config_matches_spec() {
    let c = Config::default();
    assert_eq!(c.local.model, "qwen2.5-coder:14b");
    assert_eq!(c.local.context_window, 32768);
    assert_eq!(c.step.max_attempts, 3);
    assert_eq!(c.task.max_replans, 2);
    assert_eq!(c.compaction.threshold, 0.8);
    assert_eq!(c.routing.mode, RoutingMode::Split);
}

#[test]
fn toml_overrides_defaults_and_missing_keys_keep_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("h.toml");
    std::fs::write(&p, "[local]\nmodel = \"qwen2.5-coder:32b\"\n").unwrap();
    let c = Config::load(Some(&p)).unwrap();
    assert_eq!(c.local.model, "qwen2.5-coder:32b");
    assert_eq!(c.step.max_attempts, 3);
}
```

- [ ] **Step 2: Owner runs the tests to verify they fail**

Run: `cargo test config`
Expected: compile error, `Config` not defined.

- [ ] **Step 3: Implement `Cargo.toml`, `src/config.rs`, stub `src/main.rs`, `harness.example.toml`**

Use `#[serde(default)]` on every struct so partial TOML works. `RoutingMode` and `InteractionMode` are enums with `#[serde(rename_all = "snake_case")]`. `harness.example.toml` lists every key with its default.

- [ ] **Step 4: Owner runs tests**

Run: `cargo test config`
Expected: 2 passed.

- [ ] **Step 5: Hand off for commit** — message: `feat: scaffold harness crate with config`

---

### Task 2: Message types

**Files:**
- Create: `src/message.rs`

**Interfaces:**
- Produces:
  ```rust
  pub enum Role { User, Assistant }
  pub enum ContentBlock {
      Text(String),
      ToolUse { id: String, name: String, input: serde_json::Value },
      ToolResult { tool_use_id: String, content: String, is_error: bool },
  }
  pub struct Message { pub role: Role, pub content: Vec<ContentBlock> }
  pub enum StopReason { EndTurn, ToolUse, MaxTokens }
  pub struct Usage { pub input_tokens: u32, pub output_tokens: u32 }
  pub struct Reply { pub content: Vec<ContentBlock>, pub stop_reason: StopReason, pub usage: Usage }
  impl Message { pub fn user_text(s: &str) -> Message; pub fn tool_results(v: Vec<ContentBlock>) -> Message; }
  impl Reply { pub fn tool_uses(&self) -> Vec<(&str, &str, &serde_json::Value)>; }  // (id, name, input)
  ```
- All types derive `Debug, Clone, PartialEq, Serialize, Deserialize`; `ContentBlock` uses `#[serde(tag = "type", rename_all = "snake_case")]`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn content_block_serde_roundtrip_uses_type_tag() {
    let b = ContentBlock::ToolUse { id: "t1".into(), name: "read_file".into(), input: serde_json::json!({"path":"a.rs"}) };
    let s = serde_json::to_string(&b).unwrap();
    assert!(s.contains("\"type\":\"tool_use\""));
    assert_eq!(serde_json::from_str::<ContentBlock>(&s).unwrap(), b);
}

#[test]
fn reply_tool_uses_lists_only_tool_use_blocks() {
    let r = Reply { content: vec![ContentBlock::Text("hi".into()),
        ContentBlock::ToolUse { id: "t1".into(), name: "x".into(), input: serde_json::json!({}) }],
        stop_reason: StopReason::ToolUse, usage: Usage { input_tokens: 1, output_tokens: 1 } };
    assert_eq!(r.tool_uses().len(), 1);
    assert_eq!(r.tool_uses()[0].1, "x");
}
```

- [ ] **Step 2: Owner runs** `cargo test message` — Expected: compile error.
- [ ] **Step 3: Implement `src/message.rs`** per the interface.
- [ ] **Step 4: Owner runs** `cargo test message` — Expected: 2 passed.
- [ ] **Step 5: Hand off for commit** — `feat: add typed message model`

---

### Task 3: Secret wrapper

**Files:**
- Create: `src/secret.rs`

**Interfaces:**
- Produces: `pub struct Secret(String); impl Secret { pub fn from_env(var: &str) -> anyhow::Result<Secret>; pub fn expose(&self) -> &str; }` with `Debug` printing `Secret(****)` and no `Display`, no `Serialize`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn debug_never_prints_value() {
    let s = Secret::new("hunter2".into());
    assert_eq!(format!("{:?}", s), "Secret(****)");
}

#[test]
fn from_env_missing_var_is_error() {
    assert!(Secret::from_env("HARNESS_DEFINITELY_UNSET_VAR").is_err());
}
```

- [ ] **Step 2: Owner runs** `cargo test secret` — Expected: compile error.
- [ ] **Step 3: Implement `src/secret.rs`**, with `pub fn new(String) -> Secret` for tests.
- [ ] **Step 4: Owner runs** `cargo test secret` — Expected: 2 passed.
- [ ] **Step 5: Hand off for commit** — `feat: add redacted Secret type`

---

### Task 4: Model trait and FakeModel

**Files:**
- Create: `src/model/mod.rs`, `src/model/fake.rs`

**Interfaces:**
- Consumes: Task 2 types.
- Produces:
  ```rust
  pub enum Backend { Local, Cloud }
  pub struct ToolSchema { pub name: String, pub description: String, pub input_schema: serde_json::Value }
  #[async_trait]
  pub trait Model: Send + Sync {
      fn backend(&self) -> Backend;
      fn name(&self) -> &str;
      async fn complete(&self, system: &str, messages: &[Message], tools: &[ToolSchema], max_tokens: u32)
          -> anyhow::Result<Reply>;
  }
  pub struct FakeModel { /* scripted */ }
  impl FakeModel {
      pub fn new(backend: Backend, replies: Vec<anyhow::Result<Reply>>) -> FakeModel;
      pub fn calls(&self) -> Vec<RecordedCall>;   // what complete() received, in order
  }
  pub struct RecordedCall { pub system: String, pub messages: Vec<Message>, pub tool_names: Vec<String> }
  ```
- `FakeModel` returns replies in order; when exhausted, returns `Err("fake model: no more replies")`. Uses interior mutability (`Mutex`).

- [ ] **Step 1: Write the failing tests** in `src/model/fake.rs`

```rust
#[tokio::test]
async fn fake_replays_in_order_then_errors() {
    let r1 = Reply { content: vec![ContentBlock::Text("a".into())], stop_reason: StopReason::EndTurn, usage: Usage{input_tokens:1,output_tokens:1} };
    let m = FakeModel::new(Backend::Local, vec![Ok(r1.clone())]);
    assert_eq!(m.complete("s", &[], &[], 10).await.unwrap(), r1);
    assert!(m.complete("s", &[], &[], 10).await.is_err());
    assert_eq!(m.calls().len(), 2);
    assert_eq!(m.calls()[0].system, "s");
}
```

- [ ] **Step 2: Owner runs** `cargo test fake` — Expected: compile error.
- [ ] **Step 3: Implement `src/model/mod.rs` and `src/model/fake.rs`.**
- [ ] **Step 4: Owner runs** `cargo test fake` — Expected: 1 passed.
- [ ] **Step 5: Hand off for commit** — `feat: add Model trait and FakeModel`

---

### Task 5: JSON-lines log

**Files:**
- Create: `src/log.rs`

**Interfaces:**
- Consumes: `Backend`, `Usage`.
- Produces:
  ```rust
  #[derive(Serialize)]
  pub struct LogEntry { pub ts: String /* RFC3339 */, pub task_id: String, pub step_id: Option<String>,
      pub attempt: u32, pub model: String, pub backend: Backend, pub input_tokens: u32, pub output_tokens: u32,
      pub tool_calls: Vec<String>, pub done_when_passed: Option<bool>, pub escalated: bool, pub cost_usd: f64 }
  pub struct Log { /* file handle */ }
  impl Log { pub fn open(path: &Path) -> anyhow::Result<Log>; pub fn write(&self, e: &LogEntry) -> anyhow::Result<()>; }
  ```
- `cost_usd` is 0.0 for `Backend::Local`; cloud pricing is Plan B.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn writes_one_json_line_per_entry_with_spec_fields() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("log.jsonl");
    let log = Log::open(&p).unwrap();
    log.write(&LogEntry { ts: "2026-10-17T00:00:00Z".into(), task_id: "t".into(), step_id: None, attempt: 0,
        model: "m".into(), backend: Backend::Local, input_tokens: 3, output_tokens: 4, tool_calls: vec!["read_file".into()],
        done_when_passed: None, escalated: false, cost_usd: 0.0 }).unwrap();
    log.write(&LogEntry { ts: "2026-10-17T00:00:01Z".into(), task_id: "t".into(), step_id: Some("s1".into()), attempt: 1,
        model: "m".into(), backend: Backend::Local, input_tokens: 1, output_tokens: 1, tool_calls: vec![],
        done_when_passed: Some(true), escalated: true, cost_usd: 0.0 }).unwrap();
    let text = std::fs::read_to_string(&p).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    let v: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(v["backend"], "local");
    assert_eq!(v["escalated"], true);
    assert_eq!(v["step_id"], "s1");
}
```

- [ ] **Step 2: Owner runs** `cargo test log` — Expected: compile error.
- [ ] **Step 3: Implement `src/log.rs`**; append mode; one `serde_json::to_string` + newline per write; flush each write.
- [ ] **Step 4: Owner runs** `cargo test log` — Expected: 1 passed.
- [ ] **Step 5: Hand off for commit** — `feat: add JSON-lines call log`

---

### Task 6: Tool trait, registry, path safety, `read_file`

**Files:**
- Create: `src/tools/mod.rs`, `src/tools/read_file.rs`

**Interfaces:**
- Consumes: `ToolSchema` (Task 4), `ToolsCfg` (Task 1).
- Produces:
  ```rust
  pub struct ToolCtx { pub repo_root: PathBuf, pub cfg: ToolsCfg, pub auto_confirm: bool }
  #[async_trait]
  pub trait Tool: Send + Sync {
      fn name(&self) -> &'static str;
      fn schema(&self) -> ToolSchema;                       // via schemars on the Input type
      async fn call(&self, input: serde_json::Value, ctx: &ToolCtx) -> Result<String, ToolError>;
  }
  pub struct ToolError(pub String);                          // becomes a tool_result with is_error = true
  pub struct ToolRegistry { tools: HashMap<&'static str, Box<dyn Tool>> }
  impl ToolRegistry { pub fn new() -> Self; pub fn register(&mut self, t: Box<dyn Tool>); pub fn get(&self, name: &str) -> Option<&dyn Tool>; pub fn schemas(&self) -> Vec<ToolSchema>; }
  pub fn safe_path(repo_root: &Path, requested: &str) -> Result<PathBuf, ToolError>;  // canonicalise; must start with canonical repo_root
  pub struct ReadFile;  // Input { path: String, offset: Option<usize>, limit: Option<usize> }
  ```
- `read_file` output: lines numbered `N\tcontent`, at most `min(limit, cfg.read_file_max_lines)` lines from `offset` (1-based, default 1); if truncated, final line `[truncated: showing lines A-B of T]`.

- [ ] **Step 1: Write the failing tests** in `src/tools/read_file.rs`

```rust
fn ctx(root: &Path) -> ToolCtx { ToolCtx { repo_root: root.to_path_buf(), cfg: ToolsCfg { read_file_max_lines: 3, ..Default::default() }, auto_confirm: false } }

#[tokio::test]
async fn reads_with_offset_and_limit_and_marks_truncation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "l1\nl2\nl3\nl4\nl5\n").unwrap();
    let out = ReadFile.call(serde_json::json!({"path":"a.txt","offset":2}), &ctx(dir.path())).await.unwrap();
    assert!(out.starts_with("2\tl2\n3\tl3\n4\tl4\n"));
    assert!(out.ends_with("[truncated: showing lines 2-4 of 5]"));
}

#[tokio::test]
async fn refuses_path_outside_repo() {
    let dir = tempfile::tempdir().unwrap();
    let err = ReadFile.call(serde_json::json!({"path":"../../etc/passwd"}), &ctx(dir.path())).await.unwrap_err();
    assert!(err.0.contains("outside repository"));
}

#[tokio::test]
async fn refuses_symlink_escaping_repo() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("secret"), "x").unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret"), dir.path().join("link")).unwrap();
    assert!(ReadFile.call(serde_json::json!({"path":"link"}), &ctx(dir.path())).await.is_err());
}

#[test]
fn schema_comes_from_input_type() {
    let s = ReadFile.schema();
    assert_eq!(s.name, "read_file");
    assert!(s.input_schema["properties"]["path"].is_object());
}
```

- [ ] **Step 2: Owner runs** `cargo test tools::read_file` — Expected: compile error.
- [ ] **Step 3: Implement `src/tools/mod.rs` and `src/tools/read_file.rs`.** `safe_path` canonicalises both root and `root.join(requested)`; for a not-yet-existing file (needed by `edit_file` create) canonicalise the parent instead.
- [ ] **Step 4: Owner runs** `cargo test tools::read_file` — Expected: 4 passed.
- [ ] **Step 5: Hand off for commit** — `feat: add tool registry and read_file with truncation`

---

### Task 7: `edit_file` (search and replace)

**Files:**
- Create: `src/tools/edit_file.rs`

**Interfaces:**
- Consumes: Task 6 trait and `safe_path`.
- Produces: `pub struct EditFile;` Input `{ path: String, old: String, new: String }`. Semantics: `old == ""` creates the file with `new` (error if the file exists); otherwise `old` must occur exactly once (error naming the count if 0 or >1); writes the replacement; returns `"edited <path>"` or `"created <path>"`. The builder's call from spec §14 (search-and-replace, not whole-file write) is fixed here.

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test]
async fn replaces_unique_match() { /* file "fn a(){}\n" ; old "a()" new "b()" ; file now "fn b(){}\n" */ }
#[tokio::test]
async fn errors_when_match_count_is_not_one() { /* old appears twice -> Err containing "2 matches" ; absent -> Err containing "0 matches" */ }
#[tokio::test]
async fn creates_file_when_old_is_empty_and_file_absent() { /* returns "created new.rs" ; content == new */ }
#[tokio::test]
async fn refuses_write_outside_repo() { /* path "../x" -> Err containing "outside repository" */ }
```

- [ ] **Step 2: Owner runs** `cargo test tools::edit_file` — Expected: compile error.
- [ ] **Step 3: Implement `src/tools/edit_file.rs`.**
- [ ] **Step 4: Owner runs** `cargo test tools::edit_file` — Expected: 4 passed.
- [ ] **Step 5: Hand off for commit** — `feat: add edit_file search-and-replace tool`

---

### Task 8: `run_command` with allowlist, timeout, truncation, confirmation

**Files:**
- Create: `src/tools/run_command.rs`

**Interfaces:**
- Consumes: Task 6; `ToolsCfg.run_command_allowlist`, `run_command_max_output_kb`, `run_command_timeout_secs`; `ToolCtx.auto_confirm`.
- Produces:
  ```rust
  pub struct RunCommand;  // Input { command: String }
  pub fn is_allowlisted(command: &str, allowlist: &[String]) -> bool;   // any entry is a prefix of command, on a word boundary
  pub fn confirm(prompt: &str, auto: bool) -> Result<bool, ToolError>;  // auto -> Ok(true); stdin not a tty -> Err("stdin is not a terminal; refusing"); else read y/N
  ```
- Execution: `sh -c <command>` in `repo_root` via `tokio::process` under `tokio::time::timeout`. Output format: `exit: <code>\n<last N KB of combined stdout+stderr>`; if truncated, prefix line `[truncated: full output at <repo_root>/.harness/out/<uuid>.log]` and write the full output there. Timeout → `Err(ToolError("timed out after Ns"))`, process killed.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn allowlist_is_prefix_on_word_boundary() {
    let a = vec!["cargo test".to_string()];
    assert!(is_allowlisted("cargo test foo::bar", &a));
    assert!(is_allowlisted("cargo test", &a));
    assert!(!is_allowlisted("cargo testx", &a));
    assert!(!is_allowlisted("rm -rf /", &a));
}

#[tokio::test]
async fn runs_allowlisted_command_and_reports_exit_code() {
    /* allowlist ["echo"], command "echo hi; exit 3" -> Ok, starts with "exit: 3", contains "hi" */
}

#[tokio::test]
async fn truncates_large_output_and_saves_full_copy() {
    /* max_output_kb = 1, command "yes | head -c 5000" -> contains "[truncated: full output at"; file exists with 5000 bytes */
}

#[tokio::test]
async fn times_out_and_kills() {
    /* timeout 1s, allowlist ["sleep"], command "sleep 5" -> Err containing "timed out" ; elapsed < 3s */
}

#[tokio::test]
async fn non_allowlisted_without_tty_is_refused() {
    /* allowlist [], auto_confirm false, command "echo x" -> Err containing "refusing" (tests never have a tty) */
}

#[tokio::test]
async fn non_allowlisted_with_auto_confirm_runs() {
    /* allowlist [], auto_confirm true, command "echo x" -> Ok containing "x" */
}
```

- [ ] **Step 2: Owner runs** `cargo test tools::run_command` — Expected: compile error.
- [ ] **Step 3: Implement `src/tools/run_command.rs`.** Use `atty`-equivalent via `std::io::IsTerminal`.
- [ ] **Step 4: Owner runs** `cargo test tools::run_command` — Expected: 6 passed.
- [ ] **Step 5: Hand off for commit** — `feat: add run_command with allowlist, timeout and truncation`

---

### Task 9: AgentLoop with budgets and routing exits

**Files:**
- Create: `src/agent_loop.rs`, `src/tools/routing.rs`

**Interfaces:**
- Consumes: `Model`, `ToolRegistry`, `ToolCtx`, `Log`, `LoopBudget`, message types.
- Produces:
  ```rust
  // tools/routing.rs — schemas only; AgentLoop never executes these
  #[derive(Deserialize, JsonSchema)] pub struct EscalateInput { pub reason: String, pub hint: Option<String> }
  #[derive(Deserialize, JsonSchema)] pub struct ReportInput { pub success: bool, pub diff: String, pub output: String }
  pub fn escalate_schema() -> ToolSchema; pub fn report_schema() -> ToolSchema;
  pub const ROUTING_TOOLS: [&str; 3] = ["escalate", "delegate", "report"];

  // agent_loop.rs
  pub enum BudgetKind { Turns, ToolCalls, Tokens }
  pub enum LoopExit { EndTurn { last_text: String }, Escalate(EscalateInput), Report(ReportInput),
                      Delegate(serde_json::Value) /* parsed in Plan B */, BudgetHit(BudgetKind) }
  pub struct LoopMeta { pub task_id: String, pub step_id: Option<String>, pub attempt: u32 }
  pub struct AgentLoop<'a> { /* model, tools, ctx, budget, log, meta, system, history */ }
  impl<'a> AgentLoop<'a> {
      pub fn new(model: &'a dyn Model, tools: &'a ToolRegistry, ctx: &'a ToolCtx, budget: LoopBudget,
                 log: &'a Log, meta: LoopMeta, system: String) -> Self;
      pub async fn run(&mut self, first: Message, on_event: &mut dyn FnMut(LoopEvent)) -> anyhow::Result<LoopExit>;
      pub fn history(&self) -> &[Message];
  }
  pub enum LoopEvent { Text(String), ToolCall { name: String, summary: String }, ToolResult { name: String, is_error: bool } }
  ```
- Loop body: push `first`; repeat: check budgets (turns before each call; tokens after each call; tool_calls before executing each tool) → `complete(system, history, tools.schemas() + routing schemas, max_tokens)` → write `LogEntry` → push assistant message → if `stop_reason == EndTurn` return `EndTurn`; for each `tool_use`: if name is a routing tool, parse input and return the matching `LoopExit` (parse failure → `tool_result` error and continue); else `tools.get(name)` (unknown → error result), `serde_json::from_value` into the tool's input (failure → error result with the serde message), `call` → `tool_result`. Push one user message with all results. The `max_tokens` passed to `complete` is `budget.tokens.saturating_sub(spent).min(8192)`.

- [ ] **Step 1: Write the failing tests** in `src/agent_loop.rs` (helpers `reply_text`, `reply_tool(name, input)`, and a `ToolRegistry` with `ReadFile`)

```rust
#[tokio::test] async fn end_turn_returns_last_text() { /* one reply Text("done") EndTurn -> LoopExit::EndTurn{last_text:"done"} ; log has 1 line */ }
#[tokio::test] async fn executes_tool_then_continues() { /* reply1 tool_use read_file{path:"a.txt"} ; reply2 EndTurn -> model.calls()[1].messages last is tool_result containing "1\thello" */ }
#[tokio::test] async fn unknown_tool_gives_error_result_and_continues() { /* tool_use "nope" -> next call's tool_result is_error true, content contains "unknown tool" */ }
#[tokio::test] async fn malformed_input_gives_error_result_and_continues() { /* read_file input {"path": 5} -> is_error true, content contains "invalid type" */ }
#[tokio::test] async fn escalate_returns_exit_without_executing() { /* tool_use escalate{reason:"r"} -> LoopExit::Escalate(reason=="r") ; model called once */ }
#[tokio::test] async fn malformed_escalate_is_error_result_not_exit() { /* escalate{} (missing reason) -> continues; next call sees is_error tool_result */ }
#[tokio::test] async fn turns_budget_hit() { /* budget.turns=2, three tool_use replies -> BudgetHit(Turns) ; model called exactly 2 */ }
#[tokio::test] async fn tokens_budget_hit() { /* budget.tokens=10, reply usage 8+8 -> after first call BudgetHit(Tokens) */ }
#[tokio::test] async fn tool_output_is_never_in_system() { /* after a tool call, model.calls()[1].system == original system string */ }
```

- [ ] **Step 2: Owner runs** `cargo test agent_loop` — Expected: compile error.
- [ ] **Step 3: Implement `src/tools/routing.rs` and `src/agent_loop.rs`.**
- [ ] **Step 4: Owner runs** `cargo test agent_loop` — Expected: 9 passed.
- [ ] **Step 5: Hand off for commit** — `feat: add AgentLoop with budgets and routing exits`

---

### Task 10: Ollama backend

**Files:**
- Create: `src/model/ollama.rs`
- Modify: `Cargo.toml` (add `httpmock` dev-dep if not already)

**Interfaces:**
- Consumes: `Model`, `LocalCfg`.
- Produces: `pub struct OllamaModel; impl OllamaModel { pub fn new(cfg: &LocalCfg) -> OllamaModel; }` implementing `Model` with `backend() == Local`, `name() == cfg.model`.
- Request/response shape: taken from Ollama's current `/api/chat` docs (tool calling, `stream: false`, `options.num_ctx = context_window`, `options.temperature = 0`) — the implementer checks the docs through Context7 before writing; the plan fixes only the mapping: Ollama `message.content` → `ContentBlock::Text`; each `message.tool_calls[i].function` → `ContentBlock::ToolUse` with `id = format!("call_{i}")`; `tool_calls` non-empty → `StopReason::ToolUse` else `EndTurn`; `prompt_eval_count`/`eval_count` → `Usage`. Outgoing: `ContentBlock::ToolResult` → an Ollama message with role `tool`; `ToolUse` in history → assistant message with `tool_calls`.
- Errors: non-2xx → `Err` with status and body; a reply with neither content nor tool calls → `Err("ollama: empty reply")`.

- [ ] **Step 1: Write the failing tests** using `httpmock::MockServer` as the endpoint

```rust
#[tokio::test] async fn maps_tool_call_reply() { /* mock returns one tool_call read_file{path:"a"} + eval counts -> Reply has ToolUse id "call_0", stop ToolUse, usage mapped */ }
#[tokio::test] async fn maps_text_reply_to_end_turn() { /* content "hi", no tool_calls -> Text("hi"), EndTurn */ }
#[tokio::test] async fn sends_tools_num_ctx_and_temperature_zero() { /* assert request body has tools[0].function.name, options.num_ctx == 32768, options.temperature == 0 */ }
#[tokio::test] async fn http_error_is_err_not_panic() { /* mock 500 -> complete().is_err() */ }
#[tokio::test] async fn empty_reply_is_err() { /* content "" and no tool_calls -> Err containing "empty reply" */ }
```

- [ ] **Step 2: Owner runs** `cargo test ollama` — Expected: compile error.
- [ ] **Step 3: Implement `src/model/ollama.rs`.** Endpoint string comes from `LocalCfg.endpoint` only; the model never supplies a URL.
- [ ] **Step 4: Owner runs** `cargo test ollama` — Expected: 5 passed.
- [ ] **Step 5: Hand off for commit** — `feat: add Ollama backend`

---

### Task 11: TaskRunner (local path) and end-to-end test

**Files:**
- Create: `src/task.rs`, `tests/end_to_end.rs`

**Interfaces:**
- Consumes: `AgentLoop`, `LoopExit`, `Config`, `Log`, `Model`, `ToolRegistry`.
- Produces:
  ```rust
  pub enum TaskStatus { Done, EscalationRequested { reason: String }, BudgetHit(BudgetKind), Failed(String) }
  pub struct TaskSummary { pub status: TaskStatus, pub files_changed: Vec<PathBuf>, pub turns: u32,
                           pub local_tokens: u32, pub cloud_tokens: u32, pub log_path: PathBuf }
  pub struct TaskRunner { /* cfg, local: Box<dyn Model>, registry, ctx, log */ }
  impl TaskRunner {
      pub fn new(cfg: Config, local: Box<dyn Model>, repo_root: PathBuf, log_path: PathBuf, auto_confirm: bool) -> anyhow::Result<TaskRunner>;
      pub async fn run(&mut self, task: &str, on_event: &mut dyn FnMut(LoopEvent)) -> anyhow::Result<TaskSummary>;
  }
  pub fn local_registry() -> ToolRegistry;   // read_file, edit_file, run_command (+ escalate, report schemas via AgentLoop)
  pub const LOCAL_SYSTEM_PROMPT: &str;       // see below
  ```
- `LOCAL_SYSTEM_PROMPT` (exact copy): "You are a coding agent working inside one repository. Make the change the task asks for using the tools. Read before you edit. Keep changes minimal. If the task is beyond you — it needs a database migration, touches payments or authentication, spans several services, or you do not understand it after reading the code — call `escalate` with a clear reason instead of guessing. When you are finished, reply with a short summary and stop."
- Behaviour in this plan: `LoopExit::Escalate` → `TaskStatus::EscalationRequested` (Plan B replaces with the cloud path). `files_changed` = `git diff --name-only` against the task's starting state; for a dirty tree, record `git stash create`-style tree hash at start (builder's call, spec §14): simplest is `git add -A && git write-tree` restored via `git read-tree`; implementer picks and documents in a code comment.

- [ ] **Step 1: Write the failing end-to-end tests** in `tests/end_to_end.rs` (temp dir with `git init`, one file `a.txt`)

```rust
#[tokio::test] async fn local_task_edits_file_and_finishes() {
    /* FakeModel: read_file a.txt -> edit_file(old "hello", new "bye") -> Text("done") EndTurn
       -> status Done, files_changed == ["a.txt"], a.txt contains "bye", log has 3 lines, local_tokens == sum */
}
#[tokio::test] async fn escalate_stops_with_status() {
    /* FakeModel: escalate{reason:"needs migration"} -> EscalationRequested{reason:"needs migration"}, files_changed empty */
}
#[tokio::test] async fn turns_budget_ends_run() {
    /* cfg.budget.local_main.turns = 1, FakeModel: tool_use then EndTurn -> BudgetHit(Turns) */
}
```

- [ ] **Step 2: Owner runs** `cargo test --test end_to_end` — Expected: compile error.
- [ ] **Step 3: Implement `src/task.rs`.**
- [ ] **Step 4: Owner runs** `cargo test --test end_to_end` — Expected: 3 passed.
- [ ] **Step 5: Hand off for commit** — `feat: add TaskRunner for the local path`

---

### Task 12: One-shot CLI

**Files:**
- Modify: `src/main.rs`

**Interfaces:**
- Consumes: `Config::load`, `OllamaModel`, `TaskRunner`, `LoopEvent`, `TaskSummary`.
- CLI (clap): `harness <TASK> [--config <path>] [--repo <dir>=.] [--log-file <path>=.harness/log.jsonl] [--yes]`. `--yes` sets `auto_confirm`.
- Output (spec §4a): stream `LoopEvent::Text` as-is; `ToolCall` as `▸ <name> <summary>`; `ToolResult` errors as `✗ <name>`; at exit print `status`, `files changed`, `turns`, `local tokens`, `cloud tokens`, `log`. Exit code: 0 for `Done`, 2 for `EscalationRequested`, 3 for `BudgetHit`, 1 for `Failed` or any error.

- [ ] **Step 1: Write the failing test** as a unit test on a pure helper in `main.rs`

```rust
#[test]
fn exit_code_per_status() {
    assert_eq!(exit_code(&TaskStatus::Done), 0);
    assert_eq!(exit_code(&TaskStatus::EscalationRequested { reason: "r".into() }), 2);
    assert_eq!(exit_code(&TaskStatus::BudgetHit(BudgetKind::Turns)), 3);
    assert_eq!(exit_code(&TaskStatus::Failed("x".into())), 1);
}
```

- [ ] **Step 2: Owner runs** `cargo test exit_code` — Expected: compile error.
- [ ] **Step 3: Implement `src/main.rs`**: `fn exit_code(&TaskStatus) -> i32`, `#[tokio::main] async fn main()`, event printer, summary printer.
- [ ] **Step 4: Owner runs** `cargo test` — Expected: all tests pass (count = 2+2+2+1+1+4+4+6+9+5+3+1 = 40).
- [ ] **Step 5: Manual verification of the weekend goal (owner):** with Ollama running and `qwen2.5-coder:14b` pulled, in a scratch Rust repo:

```bash
harness "add a function add(a: i32, b: i32) -> i32 to src/lib.rs with a unit test" --yes
```

Expected: tool-call lines stream; status `Done`; `src/lib.rs` changed; `.harness/log.jsonl` has one line per model call with `"backend":"local"`.

- [ ] **Step 6: Hand off for commit** — `feat: one-shot CLI running a task on the local model`

---

## Self-review notes

- Spec coverage for milestones 1–5: §4 (loop, trait, registry, log) → Tasks 4, 5, 6, 9; §4a → Task 12; §5 → Task 2; §8 truncation → Tasks 6, 8; §8 budgets (turns, tool calls, tokens) → Task 9; §8 compaction → Plan C; §9 → Task 5; §10 → Tasks 3, 6, 7, 8, 9, 10; §11 → Cargo deps, Tasks 3, 4; §12 → Task 1; §6/§7 routing beyond `LoopExit` → Plan B; §15 → Plan D.
- Names used across tasks: `ToolCtx`, `ToolError`, `ToolRegistry`, `safe_path`, `LoopBudget`, `LoopExit`, `LoopEvent`, `LoopMeta`, `TaskStatus`, `TaskSummary`, `Backend`, `LogEntry` — consistent as listed in each Interfaces block.
- Review Focus items 1–5 are pinned in Tasks 9, 6, 8, 10, 9/11 respectively.
