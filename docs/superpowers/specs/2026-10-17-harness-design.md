# Harness design

Date: 2026-10-17
Status: draft for review
Supersedes: `DESIGN.md` (kept for history; this document is the design going forward)

## 1. Aim

Do as much coding work as possible on a free local model, and spend paid cloud tokens only on the tasks that genuinely need the stronger model — without slowing the loop down to find out which is which.

What that implies:

- The local model is the default. Every task starts there. Cloud is the exception, not the planner.
- The local model decides when it is out of its depth, by calling a tool. The harness trusts that call. No deterministic check sits in front of that first decision, because checks between turns cost latency.
- The handoff to the cloud is cheap: task, reason, diff. Never the transcript.
- The human is the quality check for work the local model keeps. A wrong "I can do it" reaches the user, not a verifier. This is an accepted trade for speed.
- Everything after the first routing decision is deterministic where it can be: attempt counting, budgets, truncation, compaction, and a `done_when` check on each delegated step.
- Success is measured, not felt: a per-call log shows how many tokens went to each backend and how often escalation happened.

## 2. Goals, non-goals, anti-goals

Goals

- One agentic loop, two backends, three tools that move work between them.
- Cloud sees only briefs and reports; its token use per task is bounded by construction.
- Fast turns on the local side: no verifier between ordinary local turns.
- A log good enough to tell whether the design is saving tokens.

Non-goals (for now)

- Retrieval or a repo map (tree-sitter, LSP, ctags). Tool-output truncation is expected to be enough until the log says otherwise.
- A data-driven router. Routing is the local model's self-assessment, full stop.
- Multi-service or multi-repo tasks.
- Human review of the cloud's plan before execution. Can be added as a flag later.

Anti-goals (would make this a failure even if it works)

- Cloud tokens spent re-reading context the local model already had.
- A loop that can grow its context without bound.
- Models talking to each other. The harness is the only hub.
- Secrets or customer data appearing in prompts or logs.

## 3. Constraints

- Machine: Apple M2, 24 GB unified memory. One mid-sized local model at 4-bit quantisation.
- Local model: `qwen2.5-coder:14b` via Ollama, 32k context window. Config value; `qwen2.5-coder:32b` is the upgrade if quality is the bottleneck (≈19 GB, slower per turn).
- Cloud model: the current Claude model, behind the same `Model` trait. Config value.
- Language: Rust (see §11).
- The cloud model has `delegate`, `read_file` and allowlisted `run_command`. It never has `edit_file`. The cloud thinks; the local model does. (Designer's call.)

## 4. Architecture

The harness is the only hub. Models never call each other.

```
            your task
                |
                v
local model <-> harness <-> cloud model
     |
     v
   tools (read, edit, run)
```

- Loop: sends messages, reads replies, runs tools, feeds results back, stops when the turn ends or a budget is hit.
- `Model` trait: one interface with cloud and local backends behind it. The loop does not know which it is talking to.
- Tool registry: a map from tool name to function, with each tool's schema derived from its type. The three routing tools (`escalate`, `delegate`, `report`) are ordinary entries in this registry; the harness recognises them by name.
- Log: one JSON line per model call.

The loop decides by structure only: `stop_reason` and the name of the tool called. Never by the wording of text.

## 4a. Interaction

One-shot CLI: `harness "<task>"` runs to completion and exits.

- `end_turn` on the local main loop means the task is done. The harness prints a summary (files changed, steps kept, escalations) and exits.
- Confirmations — a non-allowlisted command, a write outside the repository — are asked on stdin. If stdin is not a terminal, the harness refuses the action and the current attempt fails with that as its error, rather than blocking.
- A session mode, where the user replies after a turn and the loop continues with history, is a later milestone (§13). Every loop limit is a config value (§12), so a one-shot run can be made as long or as short as the user wants.

## 5. Message model

Replies are typed content blocks:

- `text`: shown to the user.
- `tool_use`: a request for the harness, with a name, input and ID.
- `tool_result`: the harness's answer, matched by ID.

`stop_reason`: `tool_use` means the model is waiting for results; `end_turn` means it has finished.

## 6. The three routing tools

### `escalate` (local → harness → cloud)

The local model calls this on any turn when it judges the task is beyond it. The harness trusts the call.

Input, supplied by the local model:

- `reason` (required): why it is handing off.
- `hint` (optional): what it tried, what it suspects.

Brief, assembled by the harness, deterministically, every time:

1. the original task, verbatim as the user typed it;
2. the diff since the task began (`git diff` against the task's starting commit);
3. `reason`;
4. `hint`, if given.

Nothing else. No tool-call history, no file contents the local model read. The cloud re-reads what it needs through tools.

Why the split: the local model supplies judgement (why); the harness supplies facts (what). If the local model assembled the whole context it would sometimes drop the diff or summarise the task wrongly, and the cloud would start from a bad brief.

### `delegate` (cloud → harness → local)

The cloud returns the whole plan in one call: an ordered list of steps. Each step has:

- `file`: path to change (must exist, or the step is of kind `create`).
- `symbol`: function or type to change (omitted for `create`).
- `instruction`: what the code must do, two or three sentences.
- `done_when` (required): a concrete command that must exit 0 — a build, or a single named test.
- `constraints`: what must not change.

The harness validates the plan before any code is written: every step has a `done_when`; every `done_when` matches the `run_command` allowlist by prefix (§10); every non-`create` step names a file that exists. A plan that fails validation is rejected and the cloud is asked again with the validation error.

The harness then feeds steps to the local model one at a time, each in a fresh sub-loop (§7). The cloud is not in the conversation while steps run.

The cloud conversation is one persistent conversation per task: the brief, the plan, and any replan requests all live in it, bounded by `budget.cloud`. (Designer's call.)

If the cloud replies without calling `delegate` — plain text, a question, "already done" — the harness shows that text to the user and the run stops. It does not retry and does not guess. (Designer's call.)

### `report` (local → harness)

The local model ends a delegated step by calling `report`:

- `success`: bool — whether it believes `done_when` passes.
- `diff`: what it changed in this attempt.
- `output`: the last command output it saw.

The harness never forwards a report to the cloud on its own. Reports are consumed by the step loop (§7); only a three-times-failed step reaches the cloud.

## 7. Execution flow

```
user task
  -> local model, main loop
       -> finishes:                      done, user reviews
       -> calls escalate:                harness builds brief -> cloud
            cloud returns delegate(plan)
            harness validates plan
            for each step:
              attempt = 0
              loop:
                harness snapshots the step's files
                fresh local sub-loop with step + tools
                local calls report
                if report.success:
                  harness runs done_when itself
                  if exit 0: keep step, next step
                harness reverts the step's files to the snapshot
                attempt += 1
                if attempt == step.max_attempts:
                  replans += 1; stop if replans > task.max_replans
                  harness -> cloud with step, the attempts' errors,
                             diff of passed steps
                  cloud returns a new delegate(plan) for the remainder
                  restart "for each step" with the new plan
            all steps kept -> done, user reviews
```

Rules

- Sub-loop context is fresh per step: the step, the tool schemas, and nothing from previous steps. The diff so far is on disk; the local model reads what it needs.
- Failed attempts are reverted. Before each attempt the harness snapshots the files the step names (plus any file the attempt creates, tracked via the edit tool); a failed attempt is rolled back to that snapshot, so the next attempt starts clean rather than debugging a half-finished edit. The cloud, on replan, receives the error output of each failed attempt plus the diff of passed steps only. (Designer's call.)
- Replans per task are capped by `task.max_replans`. Hitting the cap ends the run with the state so far reported to the user.
- The local model may call `escalate` inside a delegated step. That counts as a failed attempt with `reason` as the error.
- `done_when` is run by the harness after a `success: true` report, with a timeout. A non-zero exit counts as a failed attempt exactly like `success: false`. This is the one deterministic quality check in the flow; it costs no tokens and catches the local model claiming done when it is not.
- The attempt limit (3) is a config value.
- A step whose `done_when` passed is never re-run or rolled back by a later step's failure. If the cloud's replacement plan needs to undo it, the plan says so.
- When the cloud itself cannot produce a plan that validates after `plan.max_rejections` tries, or `budget.cloud` or `task.max_replans` is hit, the loop stops and reports to the user with the state so far.

## 8. Context management

Local models have the small window, so pressure hits the local sub-loop first. Three guardrails, all in the harness:

1. Truncation at the source. Every tool caps its output. `read_file` takes an offset and a line limit. `run_command` returns the exit code and the last N KB of combined output; full output is written to a file whose path is in the result. The model is told when output was truncated and by how much.
2. Compaction. When a loop's transcript crosses a fixed fraction of the window (config, default 0.8), the harness asks the model to summarise the conversation so far — task, decisions, files touched, what is left — and replaces the history with the summary plus the last few turns. Three fields live outside the summary and are never lost: the original task, the list of files changed, and the current step.
3. Budgets per loop, with separate values for the local main loop, the local sub-loop and the cloud conversation: max turns, max tool calls, max tokens. Hitting one ends that loop with a clear status; nothing is cut off silently.

A fresh context per delegated step (§7) is the fourth guardrail and comes free with `delegate`.

Retrieval instead of reading (symbols, not files) is out of scope for now; see §2.

## 9. Logging

One JSON line per model call: timestamp, task ID, step ID, attempt, model, backend (local or cloud), input tokens, output tokens, tool calls, whether `done_when` passed, whether this call was an escalation, estimated cost.

From this log, per completed task: tokens by backend, escalations, failed attempts. That is how we know whether the split is saving tokens without losing quality.

## 10. Safety

- Endpoints are fixed in code. The model never supplies a URL.
- File paths are canonicalised and must stay inside the repository.
- `run_command` runs only commands from an allowlist in config (build, test, lint), matched by prefix so that `cargo test some::name` is allowed under `cargo test`. Anything else needs the user's confirmation on stdin (§4a). The same allowlist applies to every `done_when` the cloud supplies, checked at plan validation. (Designer's call.)
- Write actions outside the repository are refused.
- Secrets are loaded from the environment and never placed in prompts or logs.
- Tool output and file contents are data, never instructions. They are never placed in the system role.

## 11. Rust design notes

- Async: `tokio` for the loop and HTTP calls.
- HTTP: `reqwest`, streaming for model responses. Local backend talks to Ollama's HTTP API; cloud backend talks to the Anthropic Messages API.
- Serialisation: `serde` and `serde_json` for messages, tool inputs and the log.
- Schemas: `schemars` generates each tool's JSON Schema from its Rust input type, so the schema cannot drift from the function.
- Processes: `tokio::process` with timeouts for `done_when` and `run_command`.
- Messages: an enum for content blocks, so the loop is a `match`.
- Secrets: a wrapper type whose `Debug` output hides the value.
- Testing: a fake `Model` implementation that replays scripted replies, including malformed `tool_use` JSON, so the loop and the step flow are tested without network calls.

## 12. Config values

Every loop limit in this design is a config value; nothing is hard-coded.

| Key | Default | Note |
|---|---|---|
| `interaction.mode` | `one_shot` | `session` is a later milestone |
| `local.model` | `qwen2.5-coder:14b` | via Ollama |
| `local.context_window` | 32768 | |
| `cloud.model` | current Claude model | |
| `step.max_attempts` | 3 | |
| `task.max_replans` | 2 | caps the fail → replan cycle |
| `plan.max_rejections` | 2 | cloud plan failing validation |
| `routing.mode` | `split` | `cloud_only` is the baseline for §15 |
| `eval.runs_per_task` | 3 | |
| `eval.saving_threshold` | 50 | % fewer cloud tokens to count as substantial |
| `compaction.threshold` | 0.8 | fraction of window |
| `budget.local_main.{turns,tool_calls,tokens}` | builder's call | |
| `budget.local_step.{turns,tool_calls,tokens}` | builder's call | |
| `budget.cloud.{turns,tokens}` | builder's call | |
| `tools.read_file.max_lines` | builder's call | |
| `tools.run_command.max_output_kb` | builder's call | |
| `tools.run_command.allowlist` | build, test, lint commands for the repo | prefix-matched; also governs `done_when` |
| `done_when.timeout_secs` | builder's call | |

## 13. Milestones

1. Loop with a fake model, tested without network calls.
2. One real local call through the `Model` trait (Ollama).
3. Tools: `read_file`, `edit_file`, `run_command`, with truncation.
4. Logging for every call.
5. One task end to end on the local model alone. This is the weekend goal.
6. `escalate` and the cloud backend.
7. `delegate`, `report`, the step loop and the `done_when` check.
8. Compaction and budgets.
9. Session mode (`interaction.mode = session`).
10. `harness eval`: the token-saving judgement (§15).

## 14. Left to the builder

- Exact budget numbers and truncation limits (table above). Start generous, tighten from the log.
- The compaction prompt wording.
- Whether `edit_file` is a search-and-replace tool or a whole-file write. Search-and-replace is recommended for a 14B model.
- The exact Ollama request format for tool calling, to be taken from Ollama's current docs, not from memory.
- How the starting commit for the task's diff is recorded when the working tree is dirty at task start, and how the per-attempt snapshot (§7) is implemented (copy of touched files, or `git stash`-style).
- The eval sample repo (§15) is Rust, so the eval is self-contained on the laptop. Designer's call; swap for a small service in the user's work stack later if numbers closer to real use are wanted. The eight tasks and their hidden test commands are the builder's to write.

## 15. Verification: the token-saving judgement

The aim (§1) is a claim about tokens. This section is the method that proves or disproves it. It is an experiment, written down so the result cannot be argued with.

The comparison

- Baseline, the normal way: one loop, the cloud model does everything, with the same tools, truncation and budgets. In code this is `routing.mode = cloud_only`: the identical harness minus the split. Comparing against a different tool would let the saving be attributed to prompts or tooling rather than to the design.
- Treatment: `routing.mode = split`. Local first, `escalate`, `delegate`.

The task set

- A small sample repo in `eval/` with a fixed list of about eight tasks of mixed size, from "rename a function" to "add an endpoint with validation".
- Each task has a hidden test command that decides success. Neither model sees it.
- Every run starts from a clean checkout of the same commit.

Controls

- Same system prompts, same tool set, same truncation and budget config in both modes.
- Each task runs `eval.runs_per_task` times per mode, because model output varies; report mean and spread.
- Temperature 0 where the backend allows it.
- Tokens are read from the JSON log (§9), split by backend. Nothing is estimated.

The scorecard: one row per task per mode.

| task | mode | cloud in | cloud out | local tokens | calls | wall time | success |
|---|---|---|---|---|---|---|---|

Summary: cloud tokens saved (%), total tokens change (%), wall time change, success rate per mode.

The verdict rule. The harness is judged to work if, over the task set:

1. success rate in `split` is equal to or better than `cloud_only`, and
2. cloud tokens are at least `eval.saving_threshold` % lower.

Both must hold. A saving that costs success is reported as a failure of the design, not a win.

Run as `harness eval`. Later options, not built now: live measurement from the log on real tasks (with a `--compare` flag that runs a chosen task both ways on a scratch branch), ablations that switch off one mechanism at a time, and cost in money and latency alongside tokens. All read the same log.

## 16. Open questions (not blocking)

- Should the user be able to require plan review before steps run? Likely a flag later.
- What counts as task success for the log: tests pass, or no revert within N days?
- When the log shows tasks running out of window despite truncation, which retrieval approach to add first.
