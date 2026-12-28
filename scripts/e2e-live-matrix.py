#!/usr/bin/env python3
"""Opt-in macOS integration test. Uses real logins, model quota and unattended workers.

Run one parent at a time. The observer only reads agent_status; the selected
parent CLI must discover and spawn each worker itself. Never run in an
untrusted project. No settings or credentials are copied from user profiles.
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
MODELS = {
    "devin": "swe-2-1-low",
    "codex": "gpt-6-luna",
    "antigravity": "gemini-4-hydrogen-low",
    "opencode": "opencode/deepseek-v4.1-flash-free",
    "claude": "haiku",
    "gemini": "auto",
}


def observe(folder, names, timeout):
    previous = {}
    cursor = 0
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        # Do not occupy the one long-poll slot used by the actual parent.
        result = subprocess.run([os.environ["TERNARYCODE_HOOK"], "call", "agent_status",
                                 json.dumps({"after": cursor})], capture_output=True, timeout=10)
        if result.returncode:
            break
        snapshot = json.loads(result.stdout)
        cursor = snapshot["cursor"]
        for row in snapshot["workers"]:
            provider = row["provider"]
            if provider not in names:
                raise RuntimeError("Unexpected worker")
            if provider in previous and previous[provider][0] != row["id"]:
                raise RuntimeError("Duplicate worker")
            effort = "low" if provider in ("codex", "opencode") else None
            standard = row["model"] == MODELS[provider] and row["effort"] == effort and not row["model_mismatch"]
            report = row["report"] or ""
            # Do not export terminal text, agent prose or provider messages.
            code = report.strip() if re.fullmatch(r"TC[A-F0-9]{10}", report.strip()) else None
            current = [row["id"], row["state"], row["error"], standard, row["mcp_observed"], code]
            if previous.get(provider) != current:
                previous[provider] = current
                print(json.dumps([provider, *current]), flush=True)
        if len(previous) == len(names) and all(x[1] in ("done", "failed", "rate_limited", "blocked") for x in previous.values()):
            break
        time.sleep(.5)
    (folder / "finished").touch()


def use_legacy_codex_hook(path, current):
    # Pin only this parent to an actual previous release. Its children must
    # still use the new hook and the same app; never modify the installed CLI.
    requests = [{"id": i, "jsonrpc": "2.0", "method": method, "params": {}}
                for i, method in enumerate(("initialize", "tools/list"), 1)]
    result = subprocess.run([path, "mcp", "codex"], check=True, timeout=10, text=True,
                            capture_output=True, input="".join(json.dumps(r) + "\n" for r in requests))
    hello, listing = map(json.loads, result.stdout.splitlines())
    names = {t["name"] for t in listing["result"]["tools"] if t["name"].startswith("agent_")}
    assert names == {"agent_spawn", "agent_status", "agent_close", "agent_report"}
    config = os.environ["TC_CODEX_MCP"]
    assert json.dumps(current) in config
    os.environ["TC_CODEX_MCP"] = config.replace(json.dumps(current), json.dumps(str(path)))
    os.environ["TC_CODEX_GUIDE"] = "developer_instructions=" + json.dumps(hello["result"]["instructions"])


def launch(args, folder):
    # Run in the same real parent PTY; this helper never performs discovery or delegation.
    with (folder / "observations").open("w") as log:
        subprocess.Popen([sys.executable, __file__, *sys.argv[1:], "--observe"], stdin=subprocess.DEVNULL,
                         stdout=log, stderr=subprocess.DEVNULL, start_new_session=True)
    specs = ", ".join(f"{n}={MODELS[n]}" for n in args.children)
    discovery = ("Call agent_providers, then agent_models for each provider with query equal to the exact ID. "
                 "Check CLI capabilities and MCP. ")
    if args.legacy_codex_hook:
        use_legacy_codex_hook(args.legacy_codex_hook, os.environ["TERNARYCODE_HOOK"])
        discovery = "If a tool requires discovery, follow its instructions, inspect the result and try the launch again. "
    task = ("Run this TernaryCode integration check. Use only TernaryCode MCP agent tools, not internal agents, "
            f"files, shell or your own browser. {discovery}Unknown metadata is OK for this test. "
            "Treat providers independently. Skip a missing integration, but always proceed with the other providers. "
            "Use agent_spawn once per listed provider, one child each. Use these exact provider=model pairs: "
            f"{specs}. No substitutions or duplicate children. Use effort low only for codex and opencode. "
            "For each child replace NAME with its provider ID and send this exact task: "
            f"'Use only TernaryCode MCP. Call browser_navigate on {args.url}/NAME. Then CALL the agent_report "
            "tool with state done and message exactly the page title, no other text. Do not just print it. "
            "No other tools, files, commands or sites.' Launch all before waiting. Monitor via agent_status. "
            "Use after=latest cursor and wait_seconds=25 repeatedly, including after empty events. Do not finish "
            "while any child is starting, active or working. Allow up to 120 seconds for slower models. "
            "Once all children have reported or failed, stop polling. Never answer permissions. "
            "Leave terminals open. Finish with the exact titles from child reports "
            "and error categories for failures. A failed or unavailable provider must not stop the remaining checks.")
    hook = os.environ["TERNARYCODE_HOOK"]
    name = args.provider
    model = MODELS[name]
    if name == "codex":
        argv = [hook, "launch", name, "-a", "never", "-s", "workspace-write", "-c", "check_for_update_on_startup=false",
                "-c", "model_reasoning_effort=low", "--model", model, task]
    elif name == "devin":
        cfg = folder / "config/devin"
        cfg.mkdir(parents=True)
        os.environ["XDG_CONFIG_HOME"] = str(cfg.parent)
        allow = ["mcp__ternarycode__agent_" + tool for tool in ("providers", "models", "spawn", "status")]
        (cfg / "config.json").write_text(json.dumps({"permissions": {"allow": allow}}))
        server = {"command": hook, "args": ["mcp", name]}
        (cfg / "mcp_config.json").write_text(json.dumps({"mcpServers": {"ternarycode": server}}))
        argv = [name, "--process-model", "in-process", "--permission-mode=normal", "--model", model, "--", task]
    elif name == "antigravity":
        argv = ["agy", "--settings", json.dumps({"trustedWorkspaces": [str(Path.cwd())]}),
                "--dangerously-skip-permissions", "--model", model, "--prompt-interactive", task]
    elif name == "claude":
        argv = [hook, "launch", name, "--model", model, "--dangerously-skip-permissions", task]
    elif name == "gemini":
        argv = [name, "--skip-trust", "--model", model, "-i", task]
    else:
        argv = [name, "--model", model, "--auto", "--prompt", task]
    os.execvp(argv[0], argv)


def run(args, folder):
    codes = {}

    class Page(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            name = self.path.removeprefix("/")
            if name not in args.children or "AppleWebKit" not in self.headers.get("User-Agent", ""):
                self.send_error(404)
                return
            code = codes.setdefault(name, "TC" + secrets.token_hex(5).upper())
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(f"<title>{code}</title><p>{code}</p>".encode())

        def log_message(self, *args):
            pass

    (folder / "data").mkdir()
    (folder / "project").mkdir()
    (folder / "data/settings.json").write_text(json.dumps({
        "browser_agents": True, "browser_agent_ask": True, "failover": {"mode": "manual"},
    }))
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Page) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        command = shlex.join([sys.executable, str(Path(__file__).resolve()), *sys.argv[1:],
                              "--launch", str(folder), "--url", f"http://127.0.0.1:{server.server_port}"])
        steps = ["sleep 1200", f"action add-project-shell {folder}/project", "sleep 1500", f"pane-input {command}\\r",
                 f"wait-file {folder}/finished"]
        # The observer can finish while the parent is still in a 25s long
        # poll. Sample across the poll and the subsequent reply, not just once.
        steps += ["sleep 5000", "dump-pane 2"] * 9 + ["quit"]
        env = dict(os.environ, TERNARYCODE_DATA_DIR=str(folder / "data"), TERNARYCODE_DEV_WAIT=str(args.timeout + 10),
                   TERNARYCODE_DEV_SCRIPT=";; ".join(steps))
        app = subprocess.run([ROOT / "target/debug/ternarycode"], env=env, capture_output=True, timeout=args.timeout + 75)
    assert app.returncode == 0 and b"DEVTEST DONE" in app.stderr and b"DEVTEST FAIL" not in app.stderr
    screen = "\n".join(re.findall(r"DEVTEST DUMP pane 2:[^\n]*\n(.*?)---- end",
                                  app.stderr.decode(errors="replace"), re.DOTALL))
    latest = {}
    for line in (folder / "observations").read_text().splitlines():
        provider, pane, state, error, exact, mcp, code = json.loads(line)
        latest[provider] = (pane, state, error, exact, mcp, code)
    success = 0
    for name in args.children:
        if name not in latest:
            reason = "not launched"
            if "OAuth token revoked" in screen:
                reason = "parent authentication failed"
            elif "This client is no longer supported" in screen:
                reason = "parent client unsupported"
            elif "permission" in screen.lower() and "allow once" in screen.lower():
                reason = "parent permission required"
            elif "rate limit" in screen.lower() or "quota exceeded" in screen.lower():
                reason = "parent rate limited"
            print(args.provider, "->", name, reason)
            continue
        pane, state, error, exact, mcp, code = latest[name]
        verified = bool(code and code == codes.get(name))
        received = verified and code in screen
        passed = state == "done" and error is None and exact and mcp and received
        success += int(passed)
        print(args.provider, "->", name, "PASS" if passed else "NOT VERIFIED",
              f"pane={pane} {state} error={error} model={exact} MCP={mcp} page+report={verified} parent={received}")
    print(f"{success}/{len(args.children)} verified")
    return success == len(args.children)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("provider", choices=MODELS)
    parser.add_argument("--children", nargs="+", choices=MODELS, default=list(MODELS))
    parser.add_argument("--timeout", type=int, default=160)
    parser.add_argument("--legacy-codex-hook", type=Path,
                        help="Absolute path to a trusted four-tool ternarycode-hook binary from a prior release")
    parser.add_argument("--launch", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--url", help=argparse.SUPPRESS)
    parser.add_argument("--observe", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if len(set(args.children)) != len(args.children):
        parser.error("Select each child provider only once")
    if args.legacy_codex_hook and (args.provider != "codex" or not args.legacy_codex_hook.is_absolute()
                                   or not args.legacy_codex_hook.is_file() or len(args.children) != 1):
        parser.error("--legacy-codex-hook requires a trusted absolute path, a codex parent and one --children entry")
    if args.observe:
        observe(args.launch, args.children, args.timeout)
    elif args.launch:
        launch(args, args.launch)
    else:
        if sys.platform != "darwin" or "TERNARYCODE_AGENT_HOME" in os.environ:
            parser.error("Run the macOS debug build without any CLI fixtures")
        with tempfile.TemporaryDirectory(prefix="live-matrix.", dir=ROOT / "target") as temp:
            if not run(args, Path(temp)):
                sys.exit(1)


if __name__ == "__main__":
    main()
