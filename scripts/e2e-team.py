#!/usr/bin/env python3
"""Stand-in CLIs and parent-side checks for e2e.sh. No network or provider accounts."""

import json
import os
from pathlib import Path
import subprocess
import sys
import time
import tty


hook = os.environ.get("TERNARYCODE_HOOK")
cli = os.path.basename(sys.argv[0])
if sys.argv[1:] == ["models", "list", "--format", "json"] and cli == "devin":
    scenario = Path(sys.argv[0]).parent / "scenario"
    if scenario.is_file():
        mode = scenario.read_text()
        if mode == "timeout":
            time.sleep(25)
        if mode in ("empty", "invalid"):
            print('{"families":[]}' if mode == "empty" else "{")
            sys.exit(0)
        if mode == "unavailable":
            sys.exit(1)
    print(json.dumps({"families": [
        {"slug": "swe-2.1", "variants": [
            {"model_uid": "swe-2-1-xhigh", "label": "SWE-2.1 XHigh"},
            {"model_uid": "swe-2-1-high", "label": "SWE-2.1 High"}]},
        {"slug": "sonnet", "variants": [{"model_uid": "sonnet", "label": "Sonnet"}]}]}))
    sys.exit(0)
if sys.argv[1:] == ["models"] and cli == "agy":
    print("gemini-4-hydrogen-xhigh\tGemini 4 Hydrogen (XHigh)")
    print("gemini-4-hydrogen-high\tGemini 4 Hydrogen (High)")
    sys.exit(0)
if sys.argv[1:] == ["debug", "models"] and cli == "codex":
    print(json.dumps({"models": [{"slug": "hidden", "visibility": "hide"},
                                {"slug": "gpt-luna", "visibility": "list", "supported_reasoning_levels": [{"effort": "max"}]}]}))
    sys.exit(0)
if sys.argv[1:] == ["models", "--pure"] and cli == "opencode":
    print("provider/name")
    sys.exit(0)


def call(name, args=None, reject=False):
    result = subprocess.run([hook, "call", name, json.dumps(args or {})], capture_output=True, text=True, timeout=20)
    if reject:
        assert result.returncode == 1, (name, result.stdout)
        return result.stderr + result.stdout
    assert not result.returncode, (name, result.stderr, result.stdout)
    return json.loads(result.stdout)


def mcp(name, args):
    line = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}})
    raw = subprocess.check_output([hook, "mcp", "devin"], input=line + "\n", text=True, timeout=10)
    result = json.loads(raw)["result"]
    assert not result["isError"], result
    return json.loads(result["content"][0]["text"])


def wait_worker(child, predicate):
    for _ in range(55):
        row = next(r for r in call("agent_status")["workers"] if r["id"] == child)
        if predicate(row):
            return row
        time.sleep(0.1)
    raise AssertionError(row)


if os.environ.get("TC_TEST_MANAGE") and cli != "e2e-team.py":
    provider = "antigravity" if cli == "agy" else cli
    flag = {"devin": "--permission-mode=dangerous", "agy": "--dangerously-skip-permissions",
            "codex": "--dangerously-bypass-approvals-and-sandbox", "opencode": "--auto",
            "gemini": "--yolo", "claude": "--dangerously-skip-permissions"}[cli]
    # The Run Agent picker opens pane 2 directly, never as a delegated worker.
    assert sys.argv.count(flag) == int(os.environ["TERNARYCODE_PANE"] != "2"), sys.argv
    if cli == "gemini":
        assert sys.argv.count("--skip-trust") == 1
    assert "TC_WORKER_TASK" not in os.environ and "--prompt-interactive" not in sys.argv and "--" not in sys.argv, sys.argv
    expected = {"devin": "swe-2-1-high", "agy": "gemini-4-hydrogen-high", "gemini": "auto", "codex": "gpt-luna",
                "opencode": "provider/name", "claude": "sonnet"}[cli]
    assert sys.argv.count("--model") == 1 and sys.argv[sys.argv.index("--model") + 1] == expected, sys.argv
    if cli == "codex":
        assert [v for v in sys.argv if v.startswith("model_reasoning_effort=")] == ["model_reasoning_effort=max"]
    if cli == "claude":
        assert sys.argv[sys.argv.index("--effort") + 1] == "high"
    else:
        assert "--effort" not in sys.argv
    tty.setraw(sys.stdin.fileno())
    print("\x1b[?2004hREADY-" + cli + "\r\n", end="", flush=True)
    if cli == "agy":
        actual = "xhigh" if os.environ["TERNARYCODE_PANE"] == "9" else "high"
        print("   auto   \u00b7 Gemini 4 Hydrogen \u00b7 " + actual, end="", flush=True)
    if cli == "devin":
        actual = "XHigh" if os.environ["TERNARYCODE_PANE"] == "11" else "High"
        print("SWE-2.1 " + actual + "                 ctrl+o to cycle modes", end="", flush=True)
    start = "session.idle" if cli == "opencode" else "SessionStart"
    subprocess.check_output([hook, provider, start, "{}"])
    for turn in (1, 2):
        buf = b""
        while not buf.endswith(b"\x1b[201~\r"):
            buf += os.read(0, 4096)
        assert buf.startswith(b"\x1b[200~Task: "), buf
        assert ("story %d" % turn).encode() in buf and b"$HOME" in buf
        time.sleep(.35)
        call("agent_report", {"state": "done", "message": "finished %d" % turn})
    if cli == "agy":
        subprocess.check_output([hook, provider, "needs-input", "{}"])
    if cli == "codex":
        assert os.read(0, 4096).startswith(b"\x1b[200~Task:")
        subprocess.check_output([hook, provider, "PermissionRequest", "{}"])
    time.sleep(90)
elif "--version-check-test" in sys.argv:
    if cli == "claude":
        assert "--settings" in sys.argv and "--mcp-config" in sys.argv
    if cli == "codex":
        assert any("mcp_servers.ternarycode=" in a for a in sys.argv)
    if cli == "devin":
        assert sys.argv[1:3] == ["--process-model", "in-process"]
    tools = json.loads(subprocess.check_output([hook, "tools"]))["tools"]
    assert {"browser_tabs", "browser_navigate", "agent_spawn"} <= {t["name"] for t in tools}
    subprocess.check_output([hook, "call", "browser_tabs", '{"action":"list"}'], timeout=5)
    assert not call("agent_status")["workers"]
    print("MANUAL-" + cli)
elif cli == "devin":
    assert sys.argv[1:6] == ["--process-model", "in-process", "--model", "sonnet", "--"]
    assert sys.argv[6] == os.environ["TC_WORKER_TASK"] and os.environ["TC_AGENT_PROFILE"] == "devin1"
    assert not call("agent_status")["workers"]
    # Devin also loads Claude's user hooks. This must be treated as Devin's question.
    os.environ["DEVIN_PROJECT_DIR"] = os.getcwd()
    start = json.loads(subprocess.check_output([hook, "claude", "SessionStart", '{"session_id":"devin-test"}']))
    guide = start["hookSpecificOutput"]["additionalContext"]
    assert "browser_navigate" in guide and "agent_spawn" in guide
    print("Devin-worker", flush=True)
    subprocess.check_call([hook, "claude", "PreToolUse", '{"tool_name":"ask_user_question"}'])
    time.sleep(90)
elif cli == "claude":
    pane = int(os.environ["TERNARYCODE_PANE"])
    assert sys.argv.count("--dangerously-skip-permissions") == 1
    assert "--settings" in sys.argv and "--mcp-config" in sys.argv
    if "--resume" in sys.argv:
        assert pane == 3 and sys.argv[-6:] == ["--model", "sonnet", "--effort", "high", "--resume", "video-3"]
        assert "TC_WORKER_TASK" not in os.environ
        print("RESUMED-EXACT")
        sys.exit(0)
    assert sys.argv[-5:-1] == ["--model", "sonnet", "--effort", "high"]
    assert sys.argv[-1].startswith("Task: video %s\n" % pane)
    assert os.environ["TC_WORKER_TASK"] == sys.argv[-1]
    call("agent_close", {"id": 2}, reject=True)
    call("agent_close", {"id": 5}, reject=True)
    call("agent_spawn", {}, reject=True)
    subprocess.check_call([hook, "claude", "SessionStart", json.dumps({"session_id": "video-%d" % pane})])
    if pane == 3:
        call("agent_report", {"state": "working", "message": "bad delay", "retry_after_seconds": 3}, reject=True)
        call("agent_report", {"state": "rate_limited", "message": "short cooldown", "retry_after_seconds": 1})
        call("agent_report", {"state": "done", "message": "video 3 ready"})
        print("Done-worker", flush=True)
    elif pane == 4:
        time.sleep(1)
        print("Limit-worker", flush=True)
        subprocess.check_call([hook, "claude", "Stop", json.dumps({"last_assistant_message": "Usage limit reached. Try again in 10 minutes."})])
    else:
        sys.exit(7)
    time.sleep(90)
elif sys.argv[1] == "parent":
    call("agent_report", {"state": "done", "message": "no parent"}, reject=True)
    batch = {"provider": "claude", "model": "sonnet", "effort": "high",
             "tasks": [{"title": "Video %d" % i, "prompt": "video %d\nQuotes: ' \"$HOME\" `echo`" % i} for i in (3, 4, 5)]}
    call("agent_spawn", dict(batch, model="--invalid"), reject=True)
    result = mcp("agent_spawn", batch)
    assert result["created"] == [3, 4, 5], result
    for _ in range(12):
        result = mcp("agent_status", {"after": result["cursor"], "wait_seconds": 1})
        rows = result["workers"]
        if [r["state"] for r in rows] == ["done", "rate_limited", "failed"]:
            break
    else:
        raise AssertionError(result)
    assert rows[0]["report"] == "video 3 ready" and rows[2]["exit_code"] == 7, result
    assert rows[1]["profile"] == "claude1" and rows[1]["provider"] == "claude", result
    events = call("agent_status")["events"]
    assert any(e["id"] == 3 and e["retry_after_seconds"] == 1 for e in events)
    assert any(e["id"] == 4 and e["retry_after_seconds"] == 600 for e in events)
    print("TEAM-OK")
elif sys.argv[1] == "close":
    call("agent_close", {"id": 2}, reject=True)
    assert call("agent_close", {"id": 4}) == {"closed": 4}
    call("agent_close", {"id": 4}, reject=True)
    assert [r["id"] for r in call("agent_status")["workers"]] == [3, 5]
    print("CLOSE-OK")
elif sys.argv[1] == "devin-parent":
    batch = {"provider": "devin", "model": "sonnet", "tasks": [{"title": "Narration", "prompt": "Review narration"}]}
    call("agent_spawn", dict(batch, profile="claude1"), reject=True)
    result = call("agent_spawn", dict(batch, profile="devin1"))
    assert result["created"] == [3], result
    for _ in range(8):
        result = call("agent_status", {"after": result["cursor"], "wait_seconds": 1})
        if result["workers"][0]["state"] == "needs_input":
            break
    else:
        raise AssertionError(result)
    print("DEVIN-OK")
elif sys.argv[1] == "discovery":
    scenario = Path(sys.argv[2]) / "scenario"
    for mode in ("invalid", "empty", "unavailable", "timeout"):
        scenario.write_text(mode)
        error = call("agent_spawn", {"provider": "devin", "model": "swe-2-1-high", "tasks": [{"title": "Must not launch"}]}, reject=True)
        if mode == "timeout":
            assert "timed out" in error, error
        if mode == "empty":
            assert "no selectable models" in error, error
        assert not call("agent_status")["workers"]
    scenario.write_text("normal")
    assert [m["id"] for m in call("agent_models", {"provider": "devin", "query": "swe 2.1 high"})["models"]] == ["swe-2-1-high"]
    assert "not installed" in call("agent_models", {"provider": "gemini"}, reject=True)
    print("DISCOVERY-OK")
elif sys.argv[1] == "hookless":
    batch = {"provider": "devin", "model": "swe-2-1-high", "tasks": [{"title": "No hooks"}]}
    assert call("agent_spawn", batch)["created"] == [3]
    wait_worker(3, lambda r: r["can_send"])
    assert call("agent_send", {"id": 3, "prompt": "follow up"})["submitted"] == 3
    wait_worker(3, lambda r: r["report"] == "received")
    print("HOOKLESS-OK")
elif sys.argv[1] == "manage":
    for i, (provider, name, effort, expected) in enumerate([
        ("antigravity", "gemini-hydrogen", "high", "gemini-4-hydrogen-high"),
        ("devin", "swe 2.1 high", None, "swe-2-1-high"),
        ("codex", "gpt-luna", "max", "gpt-luna"),
        ("opencode", "provider/name", None, "provider/name"),
        ("gemini", "auto", None, "auto"),
        ("claude", "sonnet", "high", "sonnet"),
    ], 3):
        listed = mcp("agent_models", {"provider": provider})
        assert expected in [m["id"] for m in listed["models"]] and "hidden" not in str(listed)
        batch = {"provider": provider, "model": name, "tasks": [{"title": "Blank " + provider}]}
        if effort:
            batch["effort"] = effort
        call("agent_spawn", dict(batch, model="invalid;command"), reject=True)
        call("agent_spawn", dict(batch, effort="ultra"), reject=True)
        result = mcp("agent_spawn", batch)
        assert result["created"] == [i] and result["workers"][-1]["model"] == expected, result
        row = wait_worker(i, lambda r: r["can_send"])
        if provider in ("antigravity", "devin"):
            assert row["observed_model"] == expected, row
        print("READY-TEST", provider, flush=True)
    call("agent_send", {"id": 2, "prompt": "not a worker"}, reject=True)
    call("agent_focus", {"id": 2}, reject=True)
    for prompt in ("", "one\rcommand", "x\x1b[201~", "too big" * 1800):
        call("agent_send", {"id": 3, "prompt": prompt}, reject=True)
    for turn in (1, 2):
        for i in range(3, 9):
            assert mcp("agent_send", {"id": i, "prompt": "story %d\n'$HOME'" % turn})["submitted"] == i
            call("agent_send", {"id": i, "prompt": "busy"}, reject=True)
        for i in range(3, 9):
            wait_worker(i, lambda r: r["report"] == "finished %d" % turn)
    wait_worker(3, lambda r: r["state"] == "needs_input")
    call("agent_send", {"id": 3, "prompt": "approve"}, reject=True)
    # An approval request arrives after paste but before Enter.
    assert "Not submitted" in call("agent_send", {"id": 5, "prompt": "interrupted"}, reject=True)
    wait_worker(5, lambda r: r["state"] == "needs_input" and not r["can_send"])
    assert call("agent_send", {"id": 6, "prompt": "ongoing"})["submitted"] == 6
    call("agent_close", {"id": 6}, reject=True)
    call("agent_close", {"id": 6, "confirm_interrupt": True})
    first = call("agent_spawn", {"provider": "antigravity", "model": "Gemini Hydrogen High", "tasks": [
        {"title": "Mismatch", "prompt": "must not run"},
        {"title": "Initial task", "prompt": "story 1 $HOME"}]})
    assert first["created"] == [9, 10]
    wait_worker(9, lambda r: r["model_mismatch"] and "not sent" in (r["report"] or ""))
    call("agent_send", {"id": 9, "prompt": "no wrong tier"}, reject=True)
    wait_worker(10, lambda r: r["report"] == "finished 1")
    for i in (5, 7, 8, 9, 10):
        call("agent_close", {"id": i})
    call("agent_spawn", {"provider": "devin", "model": "swe-2-1-high", "tasks": [{"title": "Wrong effort"}]})
    wait_worker(11, lambda r: r["model_mismatch"] and not r["can_send"])
    call("agent_close", {"id": 11})
    assert mcp("agent_focus", {"id": 4})["focused"] == 4
    print("MANAGE-OK")
elif sys.argv[1] == "restored":
    rows = call("agent_status")["workers"]
    assert [r["id"] for r in rows] == [3, 5]
    assert all(r["state"] == "restored" and r["model"] == "sonnet" and r["report"] is None for r in rows)
    print("RESTORE-OK")
