# Running the harness

Every command here is one that exists in the code today. Run them from the
harness folder unless a step says otherwise.

## 1. One-time setup

Make the Rust tools visible in your shell. Needed once per new terminal, or put it
in your shell profile:

```bash
source ~/.cargo/env
```

Install Ollama from https://ollama.com, then pull the local model:

```bash
ollama pull qwen2.5-coder:14b
```

Start the Ollama server (leave it running in its own terminal):

```bash
ollama serve
```

## 2. Build and check

Confirm the code compiles, with no tests run:

```bash
cargo check --all-targets
```

Build the binary:

```bash
cargo build --release
```

The binary is then at `target/release/harness`.

## 3. Tests (you run these)

All tests:

```bash
cargo test
```

One area at a time:

```bash
cargo test agent_loop
cargo test --test end_to_end
cargo test ollama
```

## 4. Running a task

Always try a scratch repository first, not real work. A scratch repo is any
small git-free folder you don't mind changing.

Run a task in a repo:

```bash
cargo run --quiet -- "add a doc comment to the main function" --repo ~/scratch/my-rust-project
```

Same, using the built binary:

```bash
target/release/harness "add a doc comment to the main function" --repo ~/scratch/my-rust-project
```

Let it run commands outside the allowlist without asking (use with care):

```bash
target/release/harness "fix the failing test" --repo ~/scratch/my-rust-project --yes
```

Use your own config file:

```bash
target/release/harness "rename foo to bar" --repo ~/scratch/my-rust-project --config ~/harness.toml
```

Write the call log somewhere else:

```bash
target/release/harness "rename foo to bar" --repo ~/scratch/my-rust-project --log-file /tmp/run.jsonl
```

Show the help:

```bash
target/release/harness --help
```

Flags:

| Flag | What it does |
|---|---|
| `<TASK>` | The task in plain words. Required. |
| `--repo <DIR>` | The repository to work in. Defaults to the current folder. |
| `--config <FILE>` | A TOML config file. Defaults are used if omitted. |
| `--log-file <FILE>` | Where the call log goes. Defaults to `.harness/log.jsonl` in the repo. |
| `--yes` | Run commands not on the allowlist without asking. |

## 5. Reading the output

While it runs:

- `▸ read_file {...}` — the model called a tool. The text after the name is the input.
- `✗ edit_file` — that tool call failed. The model sees the error and can try again.
- Plain text — the model's own words.

At the end, a summary:

```
status:       done
files changed: a.txt
turns:        3
local tokens: 6
log:          .../.harness/log.jsonl
```

Exit codes:

| Code | Meaning |
|---|---|
| 0 | Done. |
| 1 | Failed, or an error before the task started. |
| 2 | The local model asked for escalation. The cloud path isn't built yet, so the run stops here. |
| 3 | A budget was hit (turns, tool calls or tokens). |

Check the code in a shell with `echo $?` right after the run.

## 6. Config

Every value is listed in `harness.example.toml`, with its default. To change
one, copy the file and edit only the lines you need:

```bash
cp harness.example.toml ~/harness.toml
```

Then pass it with `--config ~/harness.toml`. Missing keys keep their defaults.
A budget table needs all three of its keys (`turns`, `tool_calls`, `tokens`).

The one setting most people change first:

```toml
[local]
keep_alive_secs = 0    # 0 unloads the model after each run; -1 keeps it loaded
```

## 7. The log

Each model call adds one line to the log in JSON. Useful fields:

- `backend` — `local` for now.
- `input_tokens`, `output_tokens` — what that call used.
- `tool_calls` — the names of the tools it called.
- `escalated` — `true` if it asked for escalation.

Read it with:

```bash
cat ~/scratch/my-rust-project/.harness/log.jsonl
```

## 8. Troubleshooting

**`connection refused` or `calling ollama at http://localhost:11434`**
Ollama isn't running. Start it with `ollama serve` in another terminal.

**`cargo: command not found`**
Run `source ~/.cargo/env` in this terminal.

**`command needs confirmation and confirmation is off; refusing`**
The model asked to run a command that isn't on the allowlist, and you're not in a terminal, so it was refused. Run the task from a terminal to be asked, or add `--yes`.

**`path is outside repository`**
The model tried to read or write outside `--repo`. This is intended. Check the task wording, or run it against the right repo.

**`ollama returned 404`**
The model isn't pulled. Run `ollama pull qwen2.5-coder:14b`.

## 9. What doesn't work yet

- Escalation stops the run; the cloud model isn't wired in.
- There's no plan or step mode, so the local model does the whole task alone.
- Rolling back a failed edit isn't implemented yet.
