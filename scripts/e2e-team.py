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
if sys.argv[1:] == ["--help"] and cli in ("claude", "devin", "codex", "agy", "gemini", "opencode"):
    print("Commands:\n  mcp   Manage servers\n  --model <name>  [default: private-test-value]")
    sys.exit(0)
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
if sys.argv[1:] == ["models", "--pure", "--verbose"] and cli == "opencode":
    print("provider/name")
    print(json.dumps({"providerID": "provider", "id": "name", "capabilities": {"toolcall": True}}))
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


if os.environ.get("TC_TEST_PROVIDERS") and cli != "e2e-team.py":
    if cli == "command-code":
        if sys.argv[1:] == ["--help"]:
            print("Command Code v1.96.1\ncmd [prompt] [options]\n--list-models --no-auto-update --trust --yolo --model <model>")
            sys.exit(0)
        if sys.argv[1:] == ["--no-auto-update", "--list-models"]:
            print("Available models\n\nOpen Source\n\nmoon/Kimi-2.5   A description\nbad;id   Invalid\nclaude-sonnet-5    Language\n\nDecision models (headless only)\ntypesafe/jev  Decision")
            sys.exit(0)
        assert sys.argv[1:-1] == ["--no-auto-update","--yolo","--trust","--model","moon/Kimi-2.5"], sys.argv
        assert sys.argv[-1] == os.environ["TC_WORKER_TASK"] and "$HOME" in sys.argv[-1]
    elif cli in ("studio-cli", "demo-agent"):
        if cli == "studio-cli":
            assert os.environ["TEST_PRESET"] == "private-test-value"
        if sys.argv[1:] == ["--help"]:
            print("Studio v2.5.3\n--model <id> --prompt-interactive <task>\n  models   List models")
            sys.exit(0)
        if sys.argv[1:] == ["models"]:
            print('{"models":[{"id":"acme/blue"},{"id":"internal","hidden":true},{"id":"unsafe;echo"}]}')
            sys.exit(0)
        assert sys.argv[1:-1] == ["--model","acme/blue","--prompt-interactive"], sys.argv
        assert sys.argv[-1] == os.environ["TC_WORKER_TASK"]
    else:
        raise AssertionError(sys.argv)
    call("agent_report", {"state":"done","message":"running " + cli})
    time.sleep(60)
elif os.environ.get("TC_TEST_QUESTIONS") and cli == "claude":
    pane = int(os.environ["TERNARYCODE_PANE"])
    subprocess.check_call([hook, "claude", "SessionStart", "{}"])
    call("agent_ask", {"question": "bad\x1b"}, reject=True)
    call("agent_answer", {"id": 3, "question_id": "unknown", "answer": "test"}, reject=True)
    q = "Format for %s? API_KEY=not-a-real-secret" % pane
    if pane == 3:
        result = mcp("agent_ask", {"question": q})
    else:
        pending = call("agent_ask", {"question": q, "wait_seconds": 0})
        assert pending["pending"]
        call("agent_ask", {"question": "duplicate"}, reject=True)
        time.sleep(.8)
        result = call("agent_ask", {"question_id": pending["question_id"]})
    assert result["answer"] == "format-%s" % pane
    call("agent_ask", {"question_id": result["question_id"]}, reject=True)
    call("agent_report", {"state": "working", "message": "answered"})
    if pane == 3:
        tty.setraw(0)
        print("\x1b[2J\x1b[H\x1b[?2004h" + "-" * 46 + "\r\n\u2190  \u2610 Color  \u2610 Toppings  \u2714 Submit  \u2192\r\n\r\nWhich color do you like?\r\n\r\n  1. Red\r\n\u276f 2. Green\r\n  3. Blue\r\n  4. Type something.\r\n\r\nEnter to select \u00b7 Tab/Arrow keys to navigate \u00b7 Esc to cancel", end="", flush=True)
        subprocess.check_call([hook, "claude", "PreToolUse", '{"tool_name":"AskUserQuestion"}'])
        assert os.read(0, 1) == b"\r"
        print("\x1b[2J\x1b[H", end="", flush=True)
        call("agent_report", {"state": "done", "message": "green"})
    else:
        call("agent_ask", {"question": "Closing?"})
    time.sleep(60)
elif os.environ.get("TC_TEST_MANAGE") and cli != "e2e-team.py":
    provider = "antigravity" if cli == "agy" else cli
    flag = {"devin": "--permission-mode=dangerous", "agy": "--dangerously-skip-permissions",
            "codex": "--dangerously-bypass-approvals-and-sandbox", "opencode": "--auto",
            "gemini": "--yolo", "claude": "--dangerously-skip-permissions"}[cli]
    # The Run Agent picker opens pane 2 directly, never as a delegated worker.
    assert sys.argv.count(flag) == int(os.environ["TERNARYCODE_PANE"] != "2"), sys.argv
    worker = os.environ["TERNARYCODE_PANE"] != "2"
    names = {t["name"] for t in json.loads(subprocess.check_output([hook, "tools"]))["tools"]}
    assert {"agent_report", "agent_ask"} <= names
    assert ("agent_spawn" in names) == (not worker)
    if worker:
        assert not names.intersection({"agent_spawn", "agent_send", "agent_answer", "agent_close"})
    else:
        assert {"agent_providers", "agent_models"} <= names
    if cli == "codex":
        assert sys.argv.count("check_for_update_on_startup=false") == int(worker)
    if worker and cli in ("agy", "claude", "opencode"):
        name, value = {"agy": ("AGY_CLI_DISABLE_AUTO_UPDATE", "true"), "claude": ("DISABLE_AUTOUPDATER", "1"),
                       "opencode": ("OPENCODE_DISABLE_AUTOUPDATE", "true")}[cli]
        assert os.environ.get(name) == value
    if cli == "gemini":
        assert sys.argv.count("--skip-trust") == 1
    delegate = os.environ.get("TC_TEST_DELEGATE")
    assert ("TC_WORKER_TASK" in os.environ) == bool(delegate) and "--prompt-interactive" not in sys.argv and "--" not in sys.argv, sys.argv
    expected = {"devin": "swe-2-1-high", "agy": "gemini-4-hydrogen-high", "gemini": "auto", "codex": "gpt-luna",
                "opencode": "provider/name", "claude": "sonnet"}[cli]
    assert sys.argv.count("--model") == 1 and sys.argv[sys.argv.index("--model") + 1] == expected, sys.argv
    if cli == "codex":
        assert [v for v in sys.argv if v.startswith("model_reasoning_effort=")] == ["model_reasoning_effort=max"]
    if cli == "claude":
        assert sys.argv[sys.argv.index("--effort") + 1] == "high"
    else:
        assert "--effort" not in sys.argv
    if delegate:
        task = os.environ["TC_WORKER_TASK"]
        assert worker and cli == "codex" and sys.argv[-1] == task
        assert "src/main.rs" in task and "fn main()" in task and "Do not edit files" in task
        print("IMPACT-OK", flush=True)
        time.sleep(90)
        sys.exit(0)
    if cli == "agy":
        if worker:
            assert json.loads(sys.argv[sys.argv.index("--settings") + 1])["trustedWorkspaces"] == [os.getcwd()]
        else:
            # A direct Run must leave the CLI's workspace trust prompt intact.
            assert "--settings" not in sys.argv
    tty.setraw(sys.stdin.fileno())
    print("\x1b[?2004hREADY-" + cli + "\r\n", end="", flush=True)
    if cli == "opencode":
        print("   \u2503  Ask anything\u2026\r\n   tab agents  ctrl+p commands", end="", flush=True)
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
        if cli == "agy":
            subprocess.check_output([hook, provider, "PreInvocation", "{}"])
        time.sleep(.35)
        call("agent_report", {"state": "done", "message": "finished %d" % turn})
        if cli == "agy":
            subprocess.check_output([hook, provider, "PostToolUse", "{}"])
            subprocess.check_output([hook, provider, "PreInvocation", "{}"])
            subprocess.check_output([hook, provider, "Stop", "{}"])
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
    assert sys.argv[1:7] == ["--process-model", "in-process", "--permission-mode=dangerous", "--model", "sonnet", "--"]
    assert sys.argv[7] == os.environ["TC_WORKER_TASK"] and os.environ["TC_AGENT_PROFILE"] == "devin1"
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
    assert os.environ.get("DISABLE_AUTOUPDATER") == "1"
    assert sys.argv.count("--dangerously-skip-permissions") == 1
    assert "--settings" in sys.argv and "--mcp-config" in sys.argv
    if "--resume" in sys.argv:
        tools = json.loads(subprocess.check_output([hook, "tools"]))["tools"]
        assert {t["name"] for t in tools if t["name"].startswith("agent_")} == {"agent_report", "agent_ask"}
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
elif sys.argv[1] == "providers":
    folder = Path(sys.argv[2])
    info = mcp("agent_providers", {})
    assert "private-test-value" not in str(info) and "TEST_PRESET" not in str(info)
    by_id = {r["provider"]:r for r in info["providers"]}
    assert not by_id["command-code"]["installed"] and by_id["studio"]["installed"], by_id
    assert by_id["studio"]["preset_environment"] and by_id["codex"]["worker_updates"] == "disabled"
    assert by_id["antigravity"]["login_scope"] == "shared device login"
    assert "not installed" in call("agent_models", {"provider":"command code"}, reject=True)
    task = {"provider":"command-code","tasks":[{"title":"Test","prompt":"Keep '$HOME' literal"}]}
    assert "not installed" in call("agent_spawn", task, reject=True)
    for bad in ("../claude", "custom", "x;echo", "/bin/sh", "foo $(id)"):
        call("agent_spawn", dict(task, provider=bad), reject=True)
    (folder/"unrelated").symlink_to("claude")
    assert "not a recognized" in call("agent_models", {"provider":"unrelated"}, reject=True)
    print("MISSING-OK", flush=True)
    (folder/"command-code").symlink_to("claude")
    assert mcp("agent_providers", {"provider":"Command Code"})["providers"][0]["installed"]
    info = mcp("agent_models", {"provider":"Command Code"})
    assert info["environment"]["capabilities"]["version"] == "v1.96.1", info
    assert [r["id"] for r in info["models"]] == ["moon/Kimi-2.5","claude-sonnet-5"], info
    call("agent_spawn", dict(task, model="typesafe/jev"), reject=True)
    call("agent_spawn", dict(task, model="other", profile="claude1"), reject=True)
    assert not call("agent_status")["workers"]
    print("CATALOG-OK", flush=True)
    for i, provider, model, program in ((3,"commandcode","kimi-2.5","command-code"),(4,"Studio CLI","acme/blue","studio-cli"),(5,"demo-agent","acme/blue","demo-agent")):
        mcp("agent_providers", {"provider":provider})
        info = mcp("agent_models", {"provider":provider})
        assert "internal" not in str(info) and "private-test-value" not in str(info)
        assert info["environment"]["worker_full_access_requested"] == (program == "command-code")
        assert info["environment"]["worker_permission_flag"] == ("--yolo" if program == "command-code" else None)
        r = mcp("agent_spawn", dict(task, provider=provider, model=model))
        assert r["created"] == [i] and r["workers"][-1]["provider"] == info["provider"], r
        wait_worker(i, lambda row: row["report"] == "running " + program)
    print("DYNAMIC-OK", flush=True)
elif sys.argv[1] == "questions":
    call("agent_ask", {"question": "not a child"}, reject=True)
    call("agent_providers")
    call("agent_models", {"provider":"claude"})
    result = call("agent_spawn", {"provider":"claude","tasks":[{"title":"First","prompt":"hello"},{"title":"Second","prompt":"hello"}]})
    assert result["created"] == [3, 4]
    for _ in range(14):
        result = call("agent_status", {"after":result["cursor"],"wait_seconds":1})
        if all(w["question"] for w in result["workers"]):
            break
    assert len(result["workers"]) == 2
    for w in result["workers"]:
        assert w["state"] == "asking_parent" and "not-a-real-secret" not in w["question"]["text"], w
        assert not w["can_send"] and w["question"]["text"].startswith("Format for %s?" % w["id"])
        a = {"id":w["id"], "answer":"format-%s" % w["id"], "question_id":w["question"]["question_id"]}
        call("agent_answer", dict(a, id=7-w["id"]), reject=True)
        call("agent_send", {"id":w["id"],"prompt":"wrong channel"}, reject=True)
        assert mcp("agent_answer", a)["answered"] == w["id"]
        call("agent_answer", a, reject=True)
    print("MESSAGES-OK", flush=True)
    w = wait_worker(3, lambda r: r["question"] and r["question"]["source"] == "terminal")
    assert w["question"]["options"][1]["label"] == "Green", w
    a = {"id":3,"question_id":w["question"]["question_id"],"option":1}
    call("agent_answer", dict(a, option=99), reject=True)
    assert call("agent_answer", a)["answer_started"] == 3
    wait_worker(3, lambda r: r["report"] == "green")
    call("agent_answer", a, reject=True)
    print("NATIVE-OK", flush=True)
    w = wait_worker(4, lambda r: r["question"] and r["question"]["text"] == "Closing?")
    call("agent_close", {"id":4}, reject=True)
    call("agent_close", {"id":4,"confirm_interrupt":True})
    call("agent_answer", {"id":4,"answer":"closed","question_id":w["question"]["question_id"]}, reject=True)
    print("QUESTIONS-OK", flush=True)
elif sys.argv[1] == "parent":
    call("agent_report", {"state": "done", "message": "no parent"}, reject=True)
    batch = {"provider": "claude", "model": "sonnet", "effort": "high",
             "tasks": [{"title": "Video %d" % i, "prompt": "video %d\nQuotes: ' \"$HOME\" `echo`" % i} for i in (3, 4, 5)]}
    assert "agent_providers" in call("agent_spawn", batch, reject=True)
    call("agent_providers")
    assert "agent_models" in call("agent_spawn", {"provider":"claude","tasks":[{"title":"Blank"}]}, reject=True)
    mcp("agent_models", {"provider":"claude", "query":"haiku"})
    assert "agent_models" in call("agent_spawn", batch, reject=True)
    assert not call("agent_status")["workers"]
    mcp("agent_models", {"provider":"claude", "query":"sonnet"})
    call("agent_spawn", dict(batch, model="--invalid"), reject=True)
    result = mcp("agent_spawn", batch)
    assert result["created"] == [3, 4, 5], result
    assert "agent_providers" in call("agent_spawn", batch, reject=True)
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
    call("agent_providers")
    call("agent_models", {"provider":"devin","profile":"devin1"})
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
    call("agent_providers")
    call("agent_models", {"provider":"devin"})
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
    call("agent_providers")
    call("agent_models", {"provider":"devin"})
    batch = {"provider": "devin", "model": "swe-2-1-high", "tasks": [{"title": "No hooks"}]}
    assert call("agent_spawn", batch)["created"] == [3]
    wait_worker(3, lambda r: r["can_send"])
    assert call("agent_send", {"id": 3, "prompt": "follow up"})["submitted"] == 3
    wait_worker(3, lambda r: r["report"] == "received")
    print("HOOKLESS-OK")
elif sys.argv[1] == "manage":
    call("agent_providers")
    for i, (provider, name, effort, expected) in enumerate([
        ("antigravity", "gemini-hydrogen", "high", "gemini-4-hydrogen-high"),
        ("devin", "swe 2.1 high", None, "swe-2-1-high"),
        ("codex", "gpt-luna", "max", "gpt-luna"),
        ("opencode", "provider/name", None, "provider/name"),
        ("gemini", "auto", None, "auto"),
        ("claude", "sonnet", "high", "sonnet"),
    ], 3):
        listed = mcp("agent_models", {"provider": provider})
        assert listed["cli"]["mcp_advertised"] and "private-test-value" not in str(listed)
        if provider == "opencode":
            assert listed["models"][0]["tool_calls"] is True
        if provider == "devin":
            assert listed["models"][0]["tool_calls"] is None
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
    call("agent_providers", {"provider": "antigravity"})
    call("agent_models", {"provider": "antigravity"})
    first = call("agent_spawn", {"provider": "antigravity", "model": "Gemini Hydrogen High", "tasks": [
        {"title": "Mismatch", "prompt": "must not run"},
        {"title": "Initial task", "prompt": "story 1 $HOME"}]})
    assert first["created"] == [9, 10]
    wait_worker(9, lambda r: r["model_mismatch"] and "not sent" in (r["report"] or ""))
    call("agent_send", {"id": 9, "prompt": "no wrong tier"}, reject=True)
    wait_worker(10, lambda r: r["report"] == "finished 1")
    for i in (5, 7, 8, 9, 10):
        call("agent_close", {"id": i})
    call("agent_providers", {"provider": "devin"})
    call("agent_models", {"provider": "devin"})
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
