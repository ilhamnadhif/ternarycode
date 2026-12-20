#!/usr/bin/env python3
"""Local protocol fixtures. No credentials, network or provider calls."""
import json
import os
import sys
import subprocess
import time
from pathlib import Path


def emit(**msg):
    print(json.dumps(msg), flush=True)


def team(name, **args):
    response = subprocess.run([os.environ["TERNARYCODE_HOOK"], "call", name, json.dumps(args)],
                              capture_output=True, timeout=15, check=False)
    if response.returncode:
        raise RuntimeError(f"{name} failed: {response.stderr.decode()[:300]}")
    return json.loads(response.stdout)


provider = os.path.basename(sys.argv[0])
if provider == "claude" and "--help" in sys.argv:
    print("Commands:\n  mcp\n  --model <name>\n  --dangerously-skip-permissions")
    sys.exit(0)
if provider == "claude" and os.environ.get("TC_WORKER_TASK"):
    assert "Review layout" in os.environ["TC_WORKER_TASK"]
    question = team("agent_ask", question="Which layout should I inspect?", wait_seconds=0)
    while question["pending"]:
        question = team("agent_ask", question_id=question["question_id"], wait_seconds=5)
    assert question["answer"] == "Sidebar"
    team("agent_report", state="done", message="Reviewed layout")
    print("TREE-WORKER", flush=True)
    time.sleep(90)
    sys.exit(0)
if not any(flag in sys.argv for flag in ("app-server", "--input-format", "acp")):
    sys.exit(1)
account = Path(os.environ.get("CODEX_HOME", ""))
limit_test = account.parent.name == "native-accounts"
session = "11111111-2222-3333-4444-555555555555"
rollout = account / "sessions" / "2026" / "12" / "02" / f"rollout-2026-12-02T00-00-00-{session}.jsonl"
for line in sys.stdin:
    req = json.loads(line)
    method, rid = req.get("method"), req.get("id")
    if provider == "claude":
        if req.get("type") == "control_request":
            sid = sys.argv[sys.argv.index("--resume") + 1] if "--resume" in sys.argv else "test-claude"
            emit(type="system", subtype="init", session_id=sid)
            emit(type="control_response", response=dict(
                request_id=req["request_id"], subtype="success", response={}))
    elif provider == "agy":
        if method == "initialize":
            emit(jsonrpc="2.0", id=rid, result=dict(protocolVersion=1, agentCapabilities=dict(loadSession=True)))
        elif method in ("session/new", "session/load"):
            emit(jsonrpc="2.0", id=rid, result=dict(sessionId="test-agy"))
    elif method == "initialize":
        emit(id=rid, result=dict(userAgent="codex-fixture"))
    elif method == "model/list":
        emit(id=rid, result=dict(data=[dict(id="test-codex", displayName="Test Codex",
            supportedReasoningEfforts=[dict(reasoningEffort=e) for e in ("low", "high")])]))
    elif method in ("thread/start", "thread/resume"):
        if limit_test and account.name == "one":
            rollout.parent.mkdir(parents=True, exist_ok=True)
            rollout.write_text(json.dumps(dict(type="session_meta", payload=dict(id=session, cwd=os.getcwd()))) + "\n")
        if limit_test and account.name == "two":
            assert method == "thread/resume" and req["params"]["threadId"] == session and rollout.exists()
        emit(id=rid, result=dict(thread=dict(id=req["params"].get("threadId", session))))
    elif method == "turn/start":
        emit(method="turn/started", params=dict(turn=dict(id="t1")))
        if "hold-for-close-audit" in line:
            time.sleep(2)
        if "change the subject" in line:
            emit(method="thread/name/updated", params=dict(threadName="Different provider title"))
        if limit_test and account.name == "one":
            time.sleep(1.4)
            error = dict(message="Your workspace is out of credits. Ask your workspace owner to refill in order to continue.")
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="failed", error=error)))
            continue
        if limit_test:
            assert account.name == "two" and "unsent draft" not in line and "conversation_handoff" not in line
        if "tree fixture" in line:
            # The parent is a native app-server without a PTY. Its child uses the terminal path.
            team("agent_providers", provider="claude")
            team("agent_models", provider="claude", query="sonnet")
            child = team("agent_spawn", provider="claude", model="sonnet",
                         tasks=[dict(title="Layout audit", prompt="Review layout")])["created"][0]
            assert team("agent_status")["workers"][0]["control"] == "parent"
            for n in range(2):
                item = dict(type="collabAgentToolCall", id=f"call-{n}", tool="spawnAgent",
                            prompt=f"Inspect panel {n}", receiverThreadIds=[f"agent-{n}"],
                            agentsStates={f"agent-{n}": dict(status="completed" if n == 0 else "running")})
                emit(method="item/started", params=dict(item=item))
                emit(method="item/completed", params=dict(item=item))
            emit(method="item/agentMessage/delta", params=dict(delta=f"Tree ready {child}"))
        if "check takeover" in line:
            row = team("agent_status")["workers"][0]
            assert row["control"] == "user" and not row["can_send"]
            for method in ("agent_close", "agent_send"):
                args = json.dumps(dict(id=row["id"], prompt="Should be blocked", confirm_interrupt=True))
                result = subprocess.run([os.environ["TERNARYCODE_HOOK"], "call", method, args], capture_output=True, timeout=10)
                assert result.returncode != 0
            emit(method="item/agentMessage/delta", params=dict(delta="Control protected"))
        emit(method="item/agentMessage/delta", params=dict(delta="Resumed on two" if limit_test else "Native chat reply"))
        emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
    elif rid is not None:
        emit(id=rid, result=dict(data=[]))
