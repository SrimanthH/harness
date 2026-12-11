# Harness Design

## 1. Goal

Keep the cloud model for planning and review, run routine implementation on a local model, and stay within the user's cloud usage limit.

## 2. Core idea

- The **cloud model plans**: it reads the task and the relevant context, and writes a structured plan.
- The **local model implements** the plan one step at a time.
- **Compiler and tests decide** whether each step is accepted, retried, or escalated to the cloud.

## 3. Architecture

The harness is the only hub. Models never call each other directly.

- **Loop:** sends messages, reads replies, runs tools, feeds results back, stops when the turn ends or a limit is reached.
- **`Model` trait:** one interface with cloud and local backends behind it. The loop does not know which backend it is talking to.
- **Tool registry:** a map from tool name to function, with each tool's schema derived from its type.
- **Verifier:** runs compile and tests after each step.
- **Log:** one record per call, written as JSON lines.

## 4. Message model

Replies are typed content blocks:

- `text`: shown to the user.
- `tool_use`: a request for the harness, with a name, input and ID.
- `tool_result`: the harness's answer to a `tool_use`, matched by ID.

`stop_reason` drives the loop: `tool_use` means the model is waiting for results, `end_turn` means it has finished. The harness decides by structure, never by the wording of text.

## 5. Plan format

The cloud model returns a plan in a fixed structure. Each step has:

- the file to change,
- the function or symbol to change,
- the behaviour required,
- the test that proves it,
- what must not change.

The harness validates the plan before any code is written. A step with no test, or naming a file that does not exist, is rejected and the planner is asked again.

## 6. Routing rules

- **Stays local:** routine changes within one service, with no migrations and no changes to payments or authentication.
- **Goes to cloud:** payments, authentication, database migrations, and changes spanning several services.
- **Escalation:** after a fixed number of failed local attempts on a step, the failing step and its error go to the cloud model.

## 7. Verification

- Compile and run the relevant tests after each step.
- Retry the local model with the error output, up to a fixed limit.
- If a step breaks tests that previously passed, roll back that step.
- Only verified steps are kept.

## 8. Token budget

- Send the cloud model retrieved symbols and relevant functions, not whole files.
- Send only new test output and diffs on follow-up calls, not the full history.
- Set an output limit per call.
- Measure input tokens, output tokens and calls per completed task, split by planning, review and escalation.

## 9. Logging

One JSON line per model call: timestamp, task ID, model, backend (local or cloud), input and output tokens, tool calls, verification result, and whether it was escalated.

This log is the data for later routing decisions and for measuring whether the plan split saves tokens without losing quality.

## 10. Safety

- Endpoints are fixed in code. The model never supplies a URL.
- File paths are canonicalised and must stay inside the repository.
- Write actions need a permission check, and anything that changes external data needs confirmation.
- Secrets are loaded from the environment and never placed in prompts or logs.
- Tool output is treated as untrusted data, not instructions.

## 11. Rust design notes

- **Async:** `tokio` for the loop and HTTP calls.
- **HTTP:** `reqwest`, with streaming for model responses.
- **Serialisation:** `serde` and `serde_json` for messages and tool inputs.
- **Schemas:** `schemars` generates each tool's JSON Schema from its Rust type, so the schema cannot drift from the function.
- **Processes:** `tokio::process` with timeouts for compiler and test commands.
- **Messages:** an enum for content blocks, so the loop is a `match`.
- **Secrets:** a wrapper type that does not print its value in `Debug` output.
- **Testing:** a fake `Model` implementation, so the loop can be tested without network calls.

## 12. Milestones

1. **Loop with a fake model**, tested without network calls.
2. **One real cloud call** behind the `Model` trait.
3. **Two tools:** read a file and run the tests.
4. **Logging** for every call.
5. **One task end to end** with the local model. This is the weekend goal.
6. **Plan split:** cloud plans, local implements.
7. **Router:** rule-based first, then data-driven.

## 13. Open questions

- How is the local model chosen for each machine?
- Does a human review the plan before implementation starts, and when?
- What counts as a successful task: tests passing, review approval, or no revert within a set time?
- How much of the plan must be fixed in advance, and how much can the local model decide?
