"""Serve the local chat test and route its requests through the harness CLI."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import tempfile
import threading
from urllib.parse import urlsplit


ROOT = Path(__file__).resolve().parent
PAGE = ROOT / "escalation-test.html"
MAX_REQUEST_BYTES = 32_768
MAX_PROMPT_CHARS = 4_000
CONFIG = """\
[local]
model = "qwen2.5-coder:latest"
endpoint = "http://127.0.0.1:11434"
context_window = 4096
keep_alive_secs = 0

[budget.local_main]
turns = 3
tool_calls = 2
tokens = 256

[tools]
run_command_allowlist = []
"""


def run_harness(binary, prompt):
    if not binary.is_file():
        return {
            "kind": "error",
            "text": "",
            "detail": f"Harness executable missing at {binary}. Build it with cargo build first.",
        }
    with tempfile.TemporaryDirectory(prefix="harness-escalation-") as directory:
        root = Path(directory)
        repo = root / "repo"
        repo.mkdir()
        config = root / "test.toml"
        config.write_text(CONFIG, encoding="utf-8")
        result = subprocess.run(
            [
                str(binary), "--repo", str(repo), "--config", str(config),
                "--log-file", str(root / "run.jsonl"), "--", prompt,
            ],
            cwd=repo,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )

    # The process exit code identifies the harness result. Model prose is display-only.
    text, marker, summary = result.stdout.rstrip().rpartition("\nstatus:       ")
    if not marker:
        text = result.stdout
        summary = ""
    detail = summary.split("\nfiles changed:", 1)[0].strip()
    kinds = {0: "done", 2: "escalation", 3: "budget"}
    kind = kinds.get(result.returncode, "error")
    if kind == "error":
        detail = result.stderr.strip() or detail or f"Harness exited with code {result.returncode}."
    return {"kind": kind, "text": text.strip(), "detail": detail or kind}


class ChatServer(ThreadingHTTPServer):
    def __init__(self, address, binary):
        super().__init__(address, ChatHandler)
        self.binary = binary
        self.run_lock = threading.Lock()


class ChatHandler(BaseHTTPRequestHandler):
    def send_body(self, status, content_type, body):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.end_headers()
        self.wfile.write(body)

    def send_json(self, status, payload):
        self.send_body(status, "application/json; charset=utf-8", json.dumps(payload).encode())

    def send_error_message(self, status, detail):
        self.send_json(status, {"kind": "error", "text": "", "detail": detail})

    def allowed_hosts(self):
        port = self.server.server_port
        return {f"127.0.0.1:{port}", f"localhost:{port}"}

    def do_GET(self):
        if self.headers.get("Host") not in self.allowed_hosts():
            self.send_error(403)
            return
        if urlsplit(self.path).path != "/":
            self.send_error(404)
            return
        self.send_body(200, "text/html; charset=utf-8", PAGE.read_bytes())

    def do_POST(self):
        host = self.headers.get("Host")
        origin = self.headers.get("Origin")
        if host not in self.allowed_hosts() or (origin and origin != f"http://{host}"):
            self.send_error_message(403, "Open the chat through its localhost URL.")
            return
        if urlsplit(self.path).path != "/chat":
            self.send_error_message(404, "Unknown endpoint.")
            return
        if self.headers.get_content_type() != "application/json":
            self.send_error_message(415, "Send a JSON request.")
            return
        try:
            size = int(self.headers.get("Content-Length", "0"))
            if not 0 < size <= MAX_REQUEST_BYTES:
                raise ValueError
            data = json.loads(self.rfile.read(size))
            prompt = data.get("prompt") if isinstance(data, dict) else None
            if not isinstance(prompt, str) or not 0 < len(prompt.strip()) <= MAX_PROMPT_CHARS:
                raise ValueError
        except (ValueError, RecursionError):
            self.send_error_message(400, "Enter a prompt of up to 4,000 characters.")
            return
        if not self.server.run_lock.acquire(blocking=False):
            self.send_error_message(409, "A local model run is already in progress.")
            return
        try:
            result = run_harness(self.server.binary, prompt.strip())
        except (OSError, ValueError) as error:
            self.send_error_message(500, f"Could not run the harness: {error}")
        else:
            self.send_json(200, result)
        finally:
            self.server.run_lock.release()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument(
        "--binary", type=Path, default=ROOT.parent / "target" / "debug" / "harness.exe",
        help="Path to the compiled harness executable.",
    )
    args = parser.parse_args()
    with ChatServer(("127.0.0.1", args.port), args.binary.resolve()) as server:
        print(f"Open http://127.0.0.1:{server.server_port} (Ctrl+C to stop)", flush=True)
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass


if __name__ == "__main__":
    main()
