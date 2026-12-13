#!/usr/bin/env python3
"""Stand-in CLIs and parent-side checks for e2e.sh. No network or provider accounts."""

import json
import os
import subprocess
import sys
import time


hook = os.environ["TERNARYCODE_HOOK"]
cli = os.path.basename(sys.argv[0])


def call(name, args=None, reject=False):
    result = subprocess.run([hook, "call", name, json.dumps(args or {})], capture_output=True, text=True, timeout=10)
    if reject:
        assert result.returncode == 1, (name, result.stdout)
        return
    assert not result.returncode, (name, result.stderr, result.stdout)
    return json.loads(result.stdout)


def mcp(name, args):
    line = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}})
    raw = subprocess.check_output([hook, "mcp", "devin"], input=line + "\n", text=True, timeout=10)
    result = json.loads(raw)["result"]
    assert not result["isError"], result
    return json.loads(result["content"][0]["text"])


if "--version-check-test" in sys.argv:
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
elif sys.argv[1] == "restored":
    rows = call("agent_status")["workers"]
    assert [r["id"] for r in rows] == [3, 5]
    assert all(r["state"] == "restored" and r["model"] == "sonnet" and r["report"] is None for r in rows)
    print("RESTORE-OK")
