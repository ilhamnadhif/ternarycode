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
    assert "--input-format" in sys.argv
    def emit(**msg):
        print(json.dumps(msg), flush=True)
    for line in sys.stdin:
        req = json.loads(line)
        if req["type"] == "control_request":
            emit(type="system", subtype="init", session_id=f"questions-{pane}")
            emit(type="control_response", response=dict(
                request_id=req["request_id"], subtype="success", response={}))
        elif req["type"] == "user":
            assert "hello" in line
            break
    else:
        raise RuntimeError("No task delivered")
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
        question = dict(question="Which color?", options=[dict(label=s) for s in ("Red", "Green", "Blue")])
        emit(type="control_request", request_id="color",
             request=dict(subtype="can_use_tool", tool_name="AskUserQuestion", input=dict(questions=[question])))
        answer = json.loads(sys.stdin.readline())["response"]
        assert answer["request_id"] == "color"
        assert answer["response"]["updatedInput"]["answers"] == {"Which color?": "Green"}
        call("agent_report", {"state": "done", "message": "green"})
        emit(type="result", subtype="success", result="Green selected", is_error=False)
    else:
        call("agent_ask", {"question": "Closing?"})
    time.sleep(60)
elif os.environ.get("TC_TEST_MANAGE") and cli in ("claude", "codex", "agy"):
    # Keep CLI discovery above, then exercise the selected native transport.
    assert "TC_WORKER_TASK" not in os.environ
    names = {t["name"] for t in json.loads(subprocess.check_output([hook, "tools"]))["tools"]}
    worker = not os.environ.get("TC_TEST_PICKER")
    if worker:
        assert {"agent_report", "agent_ask"} <= names
        assert not names.intersection({"agent_spawn", "agent_send", "agent_answer", "agent_queue", "agent_close"})
    else:
        assert {"agent_providers", "agent_models", "agent_spawn"} <= names
    if cli in ("agy", "claude"):
        assert "--dangerously-skip-permissions" not in sys.argv
    if cli == "claude":
        assert sys.argv[sys.argv.index("--model") + 1] == "sonnet"
        assert sys.argv[sys.argv.index("--effort") + 1] == "high"
    native = Path(__file__).with_name("native.py")
    exec(compile(native.read_bytes(), str(native), "exec"))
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
elif cli == "claude":
    pane = int(os.environ["TERNARYCODE_PANE"])
    assert os.environ.get("DISABLE_AUTOUPDATER") == "1"
    assert "--dangerously-skip-permissions" not in sys.argv
    assert "--input-format" in sys.argv and "TC_WORKER_TASK" not in os.environ
    assert sys.argv[sys.argv.index("--model") + 1] == "sonnet"
    assert sys.argv[sys.argv.index("--effort") + 1] == "high"
    if "--resume" in sys.argv:
        assert sys.argv[sys.argv.index("--resume") + 1] == f"video-{pane}"
    tools = json.loads(subprocess.check_output([hook, "tools"]))["tools"]
    assert {t["name"] for t in tools if t["name"].startswith("agent_")} == {"agent_report", "agent_ask"}

    def emit(**msg):
        print(json.dumps(msg), flush=True)

    for line in sys.stdin:
        req = json.loads(line)
        if req["type"] == "control_request":
            emit(type="system", subtype="init", session_id=f"video-{pane}")
            emit(type="control_response", response=dict(
                request_id=req["request_id"], subtype="success", response={}))
        elif req["type"] == "user":
            assert f"Task: video {pane}" in line and "$HOME" in line
            call("agent_close", {"id": 2}, reject=True)
            call("agent_queue", {"id": 5, "action": "pause"}, reject=True)
            call("agent_close", {"id": 5}, reject=True)
            call("agent_spawn", {}, reject=True)
            if pane == 3:
                call("agent_report", {"state": "working", "message": "bad delay", "retry_after_seconds": 3}, reject=True)
                call("agent_report", {"state": "rate_limited", "message": "short cooldown", "retry_after_seconds": 1})
                call("agent_report", {"state": "done", "message": "video 3 ready"})
                emit(type="assistant", message=dict(content=[dict(type="text", text="Done-worker")]))
                emit(type="result", subtype="success", result="Done-worker", is_error=False)
            elif pane == 4:
                time.sleep(1)
                emit(type="result", subtype="error_during_execution", is_error=True,
                     result="Usage limit reached. Try again in 10 minutes.")
            else:
                sys.exit(7)
elif sys.argv[1] == "providers":
    folder = Path(sys.argv[2])
    info = mcp("agent_providers", {})
    assert "private-test-value" not in str(info) and "TEST_PRESET" not in str(info)
    by_id = {r["provider"]:r for r in info["providers"]}
    assert set(by_id) == {"claude", "antigravity", "codex"}
    assert all(row["native_chat"] for row in by_id.values())
    # Named external CLI discovery is still available for compatibility.
    by_id["studio"] = mcp("agent_providers", {"provider":"studio"})["providers"][0]
    assert by_id["studio"]["installed"] and not by_id["studio"]["native_chat"]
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
    for provider, model, program in (("commandcode","kimi-2.5","command-code"),("Studio CLI","acme/blue","studio-cli"),("demo-agent","acme/blue","demo-agent")):
        mcp("agent_providers", {"provider":provider})
        info = mcp("agent_models", {"provider":provider})
        assert "internal" not in str(info) and "private-test-value" not in str(info)
        assert info["environment"]["worker_full_access_requested"] == (program == "command-code")
        assert info["environment"]["worker_permission_flag"] == ("--yolo" if program == "command-code" else None)
        assert not info["environment"]["native_chat"]
        assert "Native child sessions" in call("agent_spawn", dict(task, provider=provider, model=model), reject=True)
        assert not call("agent_status")["workers"]
    print("DYNAMIC-OK", flush=True)
elif sys.argv[1] == "questions":
    call("agent_ask", {"question": "not a child"}, reject=True)
    call("agent_providers")
    call("agent_models", {"provider":"claude"})
    # Both writers use the same non-Git folder. Finish the first before
    # expecting the second to ask its question.
    result = call("agent_spawn", {"provider":"claude","tasks":[
        {"title":"First","prompt":"hello"}, {"title":"Second","prompt":"hello","depends_on":[1]}]})
    assert result["created"] == [3, 4]

    def answer_format(child):
        w = wait_worker(child, lambda row: row["question"])
        assert w["state"] == "asking_parent" and "not-a-real-secret" not in w["question"]["text"], w
        assert not w["can_send"] and w["question"]["text"].startswith("Format for %s?" % w["id"])
        a = {"id":w["id"], "answer":"format-%s" % w["id"], "question_id":w["question"]["question_id"]}
        call("agent_answer", dict(a, id=7-w["id"]), reject=True)
        call("agent_send", {"id":w["id"],"prompt":"wrong channel"}, reject=True)
        assert mcp("agent_answer", a)["answered"] == w["id"]
        call("agent_answer", a, reject=True)
    answer_format(3)
    print("MESSAGES-OK", flush=True)
    w = wait_worker(3, lambda r: r["question"] and r["question"]["source"] == "chat")
    assert w["question"]["options"][1]["label"] == "Green", w
    a = {"id":3,"question_id":w["question"]["question_id"],"option":1}
    call("agent_answer", dict(a, option=99), reject=True)
    assert call("agent_answer", a)["answer_started"] == 3
    wait_worker(3, lambda r: r["report"] == "green")
    call("agent_answer", a, reject=True)
    print("NATIVE-OK", flush=True)
    answer_format(4)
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
    assert rows[0]["report"] == "video 3 ready" and rows[2]["state"] == "failed" and not rows[2]["can_send"], result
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
    call("agent_providers", {"provider":"devin"})
    info = call("agent_models", {"provider":"devin","profile":"devin1"})
    assert not info["environment"]["native_chat"]
    call("agent_spawn", dict(batch, profile="claude1"), reject=True)
    assert "Native child sessions" in call("agent_spawn", dict(batch, profile="devin1"), reject=True)
    assert not call("agent_status")["workers"]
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
    call("agent_models", {"provider":"codex"})
    batch = {"provider": "codex", "model": "gpt-luna", "tasks": [{"title": "No hooks"}]}
    assert call("agent_spawn", batch)["created"] == [3]
    wait_worker(3, lambda r: r["can_send"])
    assert call("agent_send", {"id": 3, "prompt": "follow up"})["submitted"] == 3
    wait_worker(3, lambda r: r["report"] == "received")
    print("HOOKLESS-OK")
elif sys.argv[1] == "manage":
    call("agent_providers")
    for i, (provider, name, effort) in enumerate([
        ("antigravity", "gemini-4-hydrogen-high", None),
        ("codex", "gpt-luna", "max"),
        ("claude", "sonnet", "high"),
    ], 3):
        listed = mcp("agent_models", {"provider": provider})
        assert listed["cli"]["mcp_advertised"] and "private-test-value" not in str(listed)
        assert name in [m["id"] for m in listed["models"]] and "hidden" not in str(listed)
        batch = {"provider": provider, "model": name, "tasks": [{"title": "Blank " + provider}]}
        if effort:
            batch["effort"] = effort
        call("agent_spawn", dict(batch, model="invalid;command"), reject=True)
        call("agent_spawn", dict(batch, effort="ultra"), reject=True)
        result = mcp("agent_spawn", batch)
        assert result["created"] == [i] and result["workers"][-1]["model"] == name, result
        wait_worker(i, lambda r: r["can_send"] and not r["model_mismatch"])
    call("agent_send", {"id": 2, "prompt": "not a worker"}, reject=True)
    call("agent_focus", {"id": 2}, reject=True)
    call("agent_queue", {"id": 2, "action": "resume"}, reject=True)
    call("agent_queue", {"id": 3, "action": "pause"}, reject=True)
    for prompt in ("", "one\rcommand", "x\x1b[201~", "too big" * 1800):
        call("agent_send", {"id": 3, "prompt": prompt}, reject=True)
    for turn in (1, 2):
        for i in (3, 4, 5):
            assert mcp("agent_send", {"id": i, "prompt": "story %d\n'$HOME'" % turn})["submitted"] == i
            call("agent_send", {"id": i, "prompt": "busy"}, reject=True)
            # This non-Git fixture has a single shared writer slot.
            wait_worker(i, lambda r: r["report"] == "finished %d" % turn and r["can_send"])
    assert call("agent_send", {"id": 5, "prompt": "ongoing"})["submitted"] == 5
    call("agent_close", {"id": 5}, reject=True)
    call("agent_close", {"id": 5, "confirm_interrupt": True})
    call("agent_providers", {"provider":"antigravity"})
    call("agent_models", {"provider":"antigravity"})
    res = call("agent_spawn", {"provider":"antigravity","model":"gemini-4-hydrogen-high","tasks":[
        {"title":"Mismatch","prompt":"must not run"}, {"title":"Initial task","prompt":"story 1 $HOME"},
        {"title":"Waiting on mismatch","prompt":"must stay queued","depends_on":[1]}]})
    assert res["created"] == [6, 7, 8]
    wait_worker(6, lambda r: r["model_mismatch"] and r["state"] == "paused" and "not sent" in r["job"]["issue"])
    call("agent_send", {"id":6, "prompt":"no wrong tier"}, reject=True)
    call("agent_queue", {"id":6, "action":"resume"}, reject=True)
    assert mcp("agent_queue", {"id":8, "action":"pause"})["state"] == "paused"
    wait_worker(8, lambda r: r["state"] == "paused" and r["control"] == "parent")
    assert mcp("agent_queue", {"id":8, "action":"resume"})["state"] == "queued"
    wait_worker(8, lambda r: r["state"] == "queued" and r["job"]["pending"])
    call("agent_close", {"id":8, "confirm_interrupt":True})
    wait_worker(7, lambda r: r["report"] == "finished 1" and r["can_send"])
    # The mismatched assignment is paused and still holds an unsent prompt.
    call("agent_close", {"id": 6}, reject=True)
    call("agent_close", {"id": 6, "confirm_interrupt": True})
    call("agent_close", {"id": 7})
    call("agent_send", {"id": 4, "prompt": "card-question"})
    wait_worker(4, lambda r: r["state"] == "needs_input" and not r["can_send"])
    call("agent_send", {"id": 4, "prompt": "approve"}, reject=True)
    assert mcp("agent_focus", {"id": 4})["focused"] == 4
    print("MANAGE-OK")
elif sys.argv[1] == "restored":
    rows = call("agent_status")["workers"]
    assert [r["id"] for r in rows] == [3, 5]
    assert all(r["model"] == "sonnet" and r["control"] == "parent" for r in rows)
    # Restoring a workspace preserves the outcome and report of each assignment.
    assert [(r["state"], r["report"]) for r in rows] == [("done", "video 3 ready"), ("failed", None)]
    print("RESTORE-OK")
