# Harness

I started this side project to find out whether a model running on a Mac could handle routine coding work while a stronger cloud model made the harder decisions. With Apple Silicon available locally, could I get the same result while using fewer cloud tokens?

The question changed once I started building. If the cloud model already knows the exact edit or command, the harness can execute it directly. Delegating that step to a local model adds work. Local delegation has a better case when the cloud can describe the goal briefly and the local model can do the exploration, edits, and retries that would otherwise consume cloud tokens.

## What I built

The prototype is a Rust CLI that runs Qwen through Ollama. It gives the model tools for reading files, applying targeted edits, running permitted commands, and asking for escalation. The harness tracks turns, tool calls, and tokens, compacts local conversation history, and records model calls in a JSONL log.

There is also an optional OpenAI escalation path. Each cloud request is self-contained. The harness builds the context snapshot and can pass a model-written summary explicitly into a later call. The current CLI makes one advisory call per escalation. The request format and summary carryover were tested with mocks.

## What I learned

- **Tool selection and tool execution are separate.** Qwen sometimes printed a tool request as JSON in its reply. When Ollama returned a structured `read_file` call, the harness executed it and sent the file contents back. Qwen then produced a valid-looking Java program, but its edit requested file creation at a path that already existed. The full edit-and-verify loop still needs a passing live run.
- **A routing policy in a prompt can be missed.** I gave Qwen explicit tiers for local work, escalation, and unclear requests. It made a structured call for a routine file read, but answered a production migration request in prose without escalating. Rules the harness can verify directly are better candidates for enforcement in Rust.
- **Hardware affects whether delegation is worth the wait.** The local tests ran on a Windows laptop where Ollama used CPU under memory pressure. Reducing the context to 4K let the model load, but even short replies took minutes. Apple Silicon performance is still to be measured.

## The next experiment

Compare two runs on the same coding tasks with the same verification checks:

1. **Direct cloud execution.** The cloud model reads the context and sends structured edits or commands for the harness to apply.
2. **Local delegation.** The cloud model gives the local model a bounded task and reviews the resulting diff and verification output.

Measure cloud tokens, elapsed time, retries, and whether the same tests pass. The goal is to identify which tasks justify local delegation. The prototype has yet to establish a cloud token saving.

The live Java and escalation evals are in [`eval/`](eval/). The fake-model integration tests are in [`tests/`](tests/).

