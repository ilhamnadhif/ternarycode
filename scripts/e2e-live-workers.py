#!/usr/bin/env python3
"""Opt-in macOS checks using installed, signed-in CLIs. Live cases consume quota.

With no arguments only inspect catalogs. --live PROVIDER MODEL runs a real
full-access worker in a temporary project. Never run this with untrusted CLIs.
"""

import argparse
import http.server
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import subprocess
import sys
import tempfile
import threading
import time


ROOT = Path(__file__).resolve().parents[1]


def call(tool, **args):
    p = subprocess.run([os.environ["TERNARYCODE_HOOK"], "call", tool, json.dumps(args)],
                       capture_output=True, text=True, timeout=35)
    if p.returncode:
        raise RuntimeError(f"{tool} failed; inspect the isolated test session")
    return json.loads(p.stdout)


def rejected(tool, **args):
    p = subprocess.run([os.environ["TERNARYCODE_HOOK"], "call", tool, json.dumps(args)],
                       capture_output=True, timeout=35)
    assert p.returncode == 1, f"{tool} was not rejected"


def roundtrip(child, cursor):
    answer = None
    sent = False
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline:
        snapshot = call("agent_status", after=cursor, wait_seconds=1)
        cursor = snapshot["cursor"]
        worker, = snapshot["workers"]
        assert worker["id"] == child and not worker["model_mismatch"]
        assert worker["state"] not in ("failed", "rate_limited", "exited", "blocked")
        if not sent and worker["can_send"]:
            task = ("Only use TernaryCode MCP. Call agent_ask with question 'Which code?' and wait for the "
                    "reply, then call agent_report state done with exactly the answer as message. No other actions.")
            assert call("agent_send", id=child, prompt=task)["submitted"] == child
            sent = True
        elif sent and not answer and (question := worker["question"]):
            assert question["source"] == "message" and question["text"].strip() == "Which code?"
            rejected("agent_close", id=child)
            rejected("agent_send", id=child, prompt="Not submitted")
            answer = secrets.token_hex(8)
            args = dict(id=child, question_id=question["question_id"], answer=answer)
            assert call("agent_answer", **args)["answered"] == child
            rejected("agent_answer", **args)
        elif answer and worker["state"] == "done" and worker["can_send"]:
            assert (worker["report"] or "").strip() == answer
            assert call("agent_focus", id=child)["focused"] == child
            assert call("agent_close", id=child)["closed"] == child
            assert not call("agent_status")["workers"]
            print("Verified follow-up, busy guard, round trip, stale answer rejection, focus and close.")
            return
    raise TimeoutError("No verified follow-up")


def handoff(options):
    """Run from the restored parent PTY. The app driver operates only the account picker."""
    worker, = call("agent_status")["workers"]
    assert worker["id"] == 3 and worker["state"] == "restored" and worker["model"] == options.live[1]
    (options.parent / "restored").touch()
    code = secrets.token_hex(6)
    prompt = (f"Only call TernaryCode MCP agent_report with state done and message {code}. "
              f"If handed off, the new agent must call agent_report with state done and message HANDOFF-{code}. "
              "Do not change files or run commands.")
    cursor = 0
    phase = "resume"
    deadline = time.monotonic() + 150
    while time.monotonic() < deadline:
        status = call("agent_status", after=cursor, wait_seconds=1)
        cursor = status["cursor"]
        worker, = status["workers"]
        assert worker["id"] == 3 and not worker["model_mismatch"]
        assert worker["state"] not in ("failed", "rate_limited", "exited", "blocked")
        if not worker["can_send"]:
            continue
        if phase == "resume":
            assert worker["provider"] == "devin"
            assert call("agent_send", id=3, prompt=prompt)["submitted"] == 3
            phase = "devin"
        elif worker["state"] == "done" and worker["mcp_observed"]:
            if phase == "devin":
                assert worker["provider"] == "devin" and worker["report"] == code
                assert call("agent_focus", id=3)["focused"] == 3
                (options.parent / "switch").touch()
                phase = "codex"
            elif worker["provider"] == "codex" and phase == "codex":
                assert worker["report"] == "HANDOFF-" + code
                follow = f"Only call TernaryCode MCP agent_report with state done and message FOLLOW-{code}."
                assert call("agent_send", id=3, prompt=follow)["submitted"] == 3
                phase = "follow"
            elif phase == "follow":
                assert worker["provider"] == "codex" and worker["report"] == "FOLLOW-" + code
                assert call("agent_close", id=3)["closed"] == 3
                print("Verified Devin resume, handoff to Codex and follow-up in the original child pane.")
                return
    raise TimeoutError(f"No verified result for handoff phase {phase}")


def check_models(provider):
    data = call("agent_models", provider=provider)
    cli = data.get("cli") or {}
    models = data["models"]
    counts = [sum(m["tool_calls"] is v for m in models) for v in (True, False, None)]
    print(provider, "model tools yes/no/unknown", counts, "MCP configured", data["environment"]["mcp_configured"],
          "commands", cli.get("commands"), "flags", cli.get("flags"), flush=True)
    assert "agent_report" in data["worker_tools"] and "agent_spawn" not in data["worker_tools"]
    assert models and not data["availability_verified"]
    return data


def parent(options):
    providers = call("agent_providers")["providers"]
    if not options.live:
        for row in providers:
            if row.get("installed") and row["provider"] in ("claude", "codex", "antigravity", "opencode", "devin", "gemini"):
                check_models(row["provider"])
        assert not call("agent_status")["workers"]
        return

    provider, model = options.live
    data = check_models(provider)
    item = next(m for m in data["models"] if m["id"] == model)
    assert item["tool_calls"] is not False
    assert data["environment"]["worker_full_access_requested"]
    assert "browser_navigate" in data["worker_tools"]
    args = {"provider": provider, "model": model}
    if options.effort:
        assert options.effort in item["efforts"]
        args["effort"] = options.effort
    code = "TC" + secrets.token_hex(5).upper()
    received = threading.Event()

    class Page(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path != "/check" or "AppleWebKit" not in self.headers.get("User-Agent", ""):
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(f"<title>{code}</title><p>{code}</p>".encode())
            received.set()

        def log_message(self, *args):
            pass

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Page) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        task = (f"Only use TernaryCode MCP. Call browser_navigate on http://127.0.0.1:{server.server_port}/check "
                "then call agent_report with state done and only the page title as message. "
                "Do not run other tools, commands or edit files. Then stop.")
        if options.artifacts:
            task = (f'Create result.md in this working directory containing exactly {code}. '
                    'Then call TernaryCode MCP agent_report with state done, message equal to the file content, '
                    'and artifacts [{"path":"result.md","title":"Worker result","type":"document"}]. '
                    'Do not modify anything else. Stop after reporting.')
        assignment = {"title": "Live output check" if options.artifacts else "Live browser check"}
        if not options.blank:
            assignment["prompt"] = task
        result = call("agent_spawn", **args, tasks=[assignment])
        child, = result["created"]
        if options.blank:
            # Send on the first positive readiness signal, not after a startup grace period.
            deadline = time.monotonic() + 25
            while time.monotonic() < deadline:
                result = call("agent_status", after=result["cursor"])
                worker, = result["workers"]
                if worker["can_send"]:
                    assert call("agent_send", id=child, prompt=task)["submitted"] == child
                    break
                time.sleep(.05)
            else:
                raise TimeoutError("Blank child did not reach the prompt")
        deadline = time.monotonic() + 120
        last = None
        while time.monotonic() < deadline:
            result = call("agent_status", after=result["cursor"], wait_seconds=2)
            worker, = result["workers"]
            assert worker["id"] == child and not worker["model_mismatch"]
            if last != worker["state"]:
                last = worker["state"]
                print("Worker", child, last, worker["error"], flush=True)
            if options.expect_auth_failure:
                assert all(e["state"] != "done" for e in result["events"])
                if worker["state"] == "failed":
                    time.sleep(2)
                    worker, = call("agent_status")["workers"]
                    assert worker["state"] == "failed" and worker["error"] == "authentication"
                    assert "authentication" in worker["report"].lower() and not received.is_set()
                    assert not any(s in json.dumps(worker).lower() for s in ("****", "request_id", "sk-"))
                    print("Provider authentication failure reached parent; no navigation.")
                    return
            elif worker["state"] == "done" and worker["report"]:
                assert worker["report"].strip() == code and worker["mcp_observed"]
                if options.artifacts:
                    assert (options.parent / "project/result.md").read_text().strip() == code
                    assert worker["artifacts"] == [{"path": "result.md", "title": "Worker result", "type": "document"}]
                    print("Verified generated file and structured artifact in agent_status.")
                else:
                    assert received.is_set()
                    print("Verified browser request and unique result in the parent.")
                if options.roundtrip:
                    roundtrip(child, result["cursor"])
                return
            elif worker["state"] in ("failed", "exited", "rate_limited", "blocked"):
                raise RuntimeError(f"worker {worker['state']}: {worker['error']}")
        raise TimeoutError("No verified outcome")


def devin_parent(args):
    model = args.live[1]
    effort = f"effort {args.effort}" if args.effort else "no explicit effort"
    prompt = ("Use only TernaryCode MCP, no shell, files, browser or internal agents. "
              f"Call agent_providers for opencode then agent_models with query {model}. Check tool_calls and MCP. "
              f"If supported, call agent_spawn for exactly one opencode worker, model {model}, {effort}, title Test, "
              "prompt 'Only call agent_report with state done and message OKPROBE then stop. No other tools or actions.' "
              "Monitor with agent_status and cursor until final status. Never retry, change models or switch tabs. "
              "Return just PARENT:<state>:<error> from the worker fields, lowercase values, no spaces or secrets.")
    os.execvp("devin", ["devin", "--process-model", "in-process", "--permission-mode=normal",
                        "--model", args.devin_parent, "--", prompt])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", nargs=2, metavar=("PROVIDER", "MODEL"))
    parser.add_argument("--effort")
    parser.add_argument("--blank", action="store_true", help="Start empty and send immediately when can_send becomes true")
    parser.add_argument("--roundtrip", action="store_true", help="Send a follow-up and answer a worker question")
    parser.add_argument("--artifacts", action="store_true", help="Verify a real worker report, parent status and opening an output")
    parser.add_argument("--handoff-codex", action="store_true", help="Reopen the workspace, resume Devin and switch it to Codex")
    parser.add_argument("--expect-auth-failure", action="store_true")
    parser.add_argument("--devin-parent", metavar="MODEL", help="Test OpenCode auth failure with a real Devin parent")
    parser.add_argument("--parent", type=Path, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.artifacts and (not args.live or args.expect_auth_failure or args.handoff_codex or args.roundtrip):
        parser.error("--artifacts needs a single successful --live run")
    if args.blank and (not args.live or args.devin_parent):
        parser.error("--blank requires --live without --devin-parent")
    if args.roundtrip and (not args.live or args.expect_auth_failure):
        parser.error("--roundtrip requires --live without --expect-auth-failure")
    if args.handoff_codex and (not args.live or args.live[0] != "devin" or args.roundtrip or args.expect_auth_failure):
        parser.error("--handoff-codex requires --live devin MODEL without --roundtrip or --expect-auth-failure")
    if args.devin_parent and not (args.live and args.live[0] == "opencode" and args.expect_auth_failure):
        parser.error("--devin-parent requires --live opencode MODEL --expect-auth-failure")
    for name in [*(args.live or []), args.effort, args.devin_parent]:
        if name is not None and not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._:/-]{0,127}", name):
            parser.error("Use an exact provider, model or effort ID.")
    if args.parent:
        if args.devin_parent:
            devin_parent(args)
        if args.handoff_codex and (args.parent / "passed").exists():
            handoff(args)
            (args.parent / "handoff-ok").touch()
            return
        try:
            parent(args)
            (args.parent / "passed").touch()
        finally:
            (args.parent / "finished").touch()
        return
    if not args.live and (args.effort or args.expect_auth_failure):
        parser.error("--effort and --expect-auth-failure require --live")
    binary = ROOT / "target/debug/ternarycode"
    if sys.platform != "darwin" or not binary.is_file() or "TERNARYCODE_AGENT_HOME" in os.environ:
        parser.error("Run on macOS after cargo build -p ternarycode -p tc-agent, without CLI fixtures")
    with tempfile.TemporaryDirectory(prefix="live-workers.", dir=ROOT / "target") as temp:
        folder = Path(temp)
        (folder / "project").mkdir()
        (folder / "data").mkdir()
        settings = folder / "data/settings.json"
        settings.write_text(json.dumps({"worker_full_access": False, "browser_agents": not args.devin_parent,
                                        "browser_agent_ask": True, "failover": {"mode": "manual"}}))
        steps = ["sleep 1300", f"action add-project {folder}/project", "sleep 1600"]
        command = shlex.join([sys.executable, str(Path(__file__).resolve()), "--parent", temp, *sys.argv[1:]])
        env = dict(os.environ, TERNARYCODE_DATA_DIR=str(folder / "data"),
                   TERNARYCODE_DEV_WAIT="300" if args.roundtrip else "160")
        if args.devin_parent:
            # The test parent gets only these four MCP approvals, never global bypass.
            config = folder / "config/devin"
            config.mkdir(parents=True)
            env["XDG_CONFIG_HOME"] = str(config.parent)
            tools = ["agent_providers", "agent_models", "agent_spawn", "agent_status"]
            allow = ["mcp__ternarycode__" + tool for tool in tools]
            (config / "config.json").write_text(json.dumps({"permissions": {"allow": allow}}))
            server = {"command": str(binary.with_name("ternarycode-hook")), "args": ["mcp", "devin"]}
            (config / "mcp_config.json").write_text(json.dumps({"mcpServers": {"ternarycode": server}}))
            steps += [f"pane-input {command}\\r", "wait-agent devin", "wait-tabs 0:2 1:3",
                      "wait-screen PARENT:failed:authentication", "dump-pane 2", "quit"]
        else:
            steps += [f"pane-input {command} > {shlex.quote(temp)}/result 2>&1\\r", f"wait-file {temp}/finished", "sleep 2500"]
            if args.artifacts:
                steps += ["click panel-toggle:Outputs", "wait-shown output:0", "click output:0", "wait-active result.md"]
                steps += ["wait-hidden output:1"]
                if "TERNARYCODE_SHOT_DIR" in env:
                    steps += ["sleep 500", "shot live-output"]
            steps += ["quit"]
        env["TERNARYCODE_DEV_SCRIPT"] = ";; ".join(steps)
        result = subprocess.run([binary], env=env, capture_output=True, timeout=360 if args.devin_parent or args.roundtrip else 195)
        if (folder / "result").exists():
            print((folder / "result").read_text())
        assert result.returncode == 0 and b"DEVTEST DONE" in result.stderr and b"DEVTEST FAIL" not in result.stderr
        assert "worker_full_access" not in json.loads(settings.read_text())
        if args.devin_parent:
            calls = re.findall(r"Called (agent_\w+) from ternarycode", result.stderr.decode(errors="replace"))
            assert calls[:4] == tools and calls.count("agent_spawn") == 1, calls
            print("Devin -> OpenCode: verified preflight, spawn and PARENT:failed:authentication.")
        else:
            assert (folder / "passed").exists()
        if args.handoff_codex:
            steps = ["sleep 1550", "click session-pane:2", "sleep 1000",
                     f"pane-input {command} > {shlex.quote(temp)}/handoff-result 2>&1\\r",
                     f"wait-file {folder}/restored", "click session-pane:3", "wait-shown resume:3", "click resume:3",
                     f"wait-file {folder}/switch", "wait-shown usage-focus:devin1", "sleep 1200", "click usage-meter",
                     "wait-shown usage-provider:codex", "click usage-provider:codex", "wait-shown usage-action:chatgpt1",
                     "click usage-action:chatgpt1", "wait-shown usage-confirm", "click usage-confirm",
                     "wait-shown usage-focus:chatgpt1", f"wait-file {folder}/handoff-ok", "quit"]
            env["TERNARYCODE_DEV_SCRIPT"] = ";; ".join(steps)
            env["TERNARYCODE_DEV_WAIT"] = "60"
            result = subprocess.run([binary], env=env, capture_output=True, timeout=215)
            print((folder / "handoff-result").read_text())
            assert result.returncode == 0 and b"DEVTEST DONE" in result.stderr and b"DEVTEST FAIL" not in result.stderr
            assert (folder / "handoff-ok").exists()


if __name__ == "__main__":
    main()
