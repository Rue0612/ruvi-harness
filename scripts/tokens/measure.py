#!/usr/bin/env python3
"""Counts what an agent of the harness sends to its model, without a model.

usage: measure.py --driver PATH --rig PATH --indexer PATH [--out DIR] [NAME...]

Each scenario of scenarios.json runs the real `claude` through the real
driver, against `fake_api.py` on this machine, with scripted answers. The
harness tools run for real on a throwaway clone of this repository, outside
any sandbox: only the scripted calls of scenarios.json run.
"""

import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request

sys.dont_write_bytecode = True
import report  # noqa: E402

HERE = pathlib.Path(__file__).resolve().parent
MODEL = "claude-sonnet-5-6"
PORT = 8765
TOOLS = (
    "output_read shell_cargo shell_git verify lsp_diagnostics chat_read read_slice "
    "read_symbol repo_map find_uses list_files search_text propose_team ruvi_help"
).split()


def rules(rig, project):
    """What the daemon tells an agent at the start (decision 0090)."""
    command = [rig, "rules", project]
    return subprocess.run(command, capture_output=True, text=True, check=True).stdout.rstrip("\n")


class Driver:
    def __init__(self, path, env):
        self.child = subprocess.Popen(
            [path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, text=True
        )
        self.last = 0

    def send(self, message):
        self.child.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        self.child.stdin.flush()

    def call(self, method, params):
        self.last += 1
        self.send({"id": self.last, "method": method, "params": params})
        for line in self.child.stdout:
            answer = json.loads(line)
            if answer.get("method") == "driver/request_permission":
                self.send({"id": answer["id"], "result": {"decision": "allow"}})
            elif answer.get("id") == self.last and "method" not in answer:
                if "error" in answer:
                    raise RuntimeError(f"{method}: {answer['error']['message']}")
                return answer["result"]
        raise RuntimeError(f"the driver ended during {method}")

    def close(self):
        self.child.stdin.close()
        self.child.wait(timeout=30)


def post_script(steps):
    url = f"http://127.0.0.1:{PORT}/script"
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    opener.open(url, data=json.dumps(steps).encode(), timeout=10).read()


def clone(work):
    project = work / "project"
    source = HERE.parent.parent
    subprocess.run(["git", "clone", "-q", "--local", source, project], check=True)
    pinned = json.loads((HERE / "scenarios.json").read_text())["commit"]
    subprocess.run(["git", "-C", project, "checkout", "-q", pinned], check=True)
    # The rig has no sandbox, so it only serves a clone marked as throwaway.
    (project / ".git" / "ruvi-token-run").touch()
    return project


def run(name, chats, options, out):
    # A fixed place, so the paths in the requests have the same length each time.
    work = pathlib.Path(tempfile.gettempdir()) / "ruvi-token-run"
    shutil.rmtree(work, ignore_errors=True)
    (work / "home").mkdir(parents=True)
    project = clone(work)
    requests = out / name
    shutil.rmtree(requests, ignore_errors=True)
    empty = work / "empty.json"
    empty.write_text("[]")
    server = subprocess.Popen(
        [sys.executable, HERE / "fake_api.py", str(PORT), empty, requests]
    )
    env = {
        "PATH": os.environ["PATH"],
        "HOME": str(work / "home"),
        "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{PORT}",
        "ANTHROPIC_API_KEY": "placeholder",
        # The toolchain that is here, so `cargo` downloads nothing.
        "RUSTUP_HOME": os.environ.get("RUSTUP_HOME", str(pathlib.Path.home() / ".rustup")),
        "CARGO_HOME": os.environ.get("CARGO_HOME", str(pathlib.Path.home() / ".cargo")),
        "CARGO_NET_OFFLINE": "true",
    }
    sessions = []
    try:
        time.sleep(0.5)
        for number, chat in enumerate(chats):
            driver = Driver(options.driver, env)
            driver.call("driver/initialize", {"protocolVersion": 1})
            server_spec = {
                "name": "ruvi-harness",
                "command": str(options.rig),
                "args": ["serve", str(project), str(options.indexer)]
                + (["team"] if chat.get("team") else []),
                "non_edit_tools": TOOLS,
            }
            opened = driver.call(
                "driver/session_open",
                {
                    "cwd": str(project),
                    "model": MODEL,
                    "capsuleContext": rules(options.rig, project),
                    "mcp_servers": [server_spec],
                },
            )
            before = set(requests.glob("*.json"))
            for turn in chat["turns"]:
                post_script(turn["steps"])
                driver.call(
                    "driver/prompt",
                    {
                        "sessionId": opened["sessionId"],
                        "prompt": turn["prompt"],
                        "mode": turn.get("mode", "build"),
                    },
                )
            driver.close()
            new = sorted(set(requests.glob("*.json")) - before)
            sessions.append([p.name for p in new if not p.stem.endswith("-aux")])
            print(f"{name}: chat {number + 1}, {len(sessions[-1])} requests", file=sys.stderr)
    finally:
        server.terminate()
        server.wait()
    # Where the question is what an earlier chat saves, only the last one counts.
    if chats[-1].get("only_count_this"):
        sessions = sessions[-1:]
    (requests / "sessions.txt").write_text(json.dumps(sessions))


def main():
    parser = argparse.ArgumentParser()
    for name in ("driver", "rig", "indexer"):
        parser.add_argument(f"--{name}", required=True, type=lambda p: pathlib.Path(p).resolve())
    parser.add_argument("--out", type=pathlib.Path, default=pathlib.Path("target/tokens"))
    parser.add_argument("names", nargs="*")
    options = parser.parse_args()
    out = options.out.resolve()
    scenarios = json.loads((HERE / "scenarios.json").read_text())["scenarios"]
    for name in options.names or scenarios:
        run(name, scenarios[name], options, out)
    version = subprocess.run(
        ["claude", "--version"], capture_output=True, text=True, check=True
    ).stdout.strip()
    print(f"\n{version}\n")
    report.table(out, options.names or list(scenarios))


if __name__ == "__main__":
    main()
