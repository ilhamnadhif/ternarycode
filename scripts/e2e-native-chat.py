#!/usr/bin/env python3
"""Local protocol fixtures. No credentials, network or provider calls."""
import json
import os
import sys
import time
from pathlib import Path


def emit(**msg):
    print(json.dumps(msg), flush=True)


provider = os.path.basename(sys.argv[0])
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
        if limit_test and account.name == "one":
            time.sleep(1.4)
            error = dict(message="Your workspace is out of credits. Ask your workspace owner to refill in order to continue.")
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="failed", error=error)))
            continue
        if limit_test:
            assert account.name == "two" and "unsent draft" not in line and "conversation_handoff" not in line
        emit(method="item/agentMessage/delta", params=dict(delta="Resumed on two" if limit_test else "Native chat reply"))
        emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
    elif rid is not None:
        emit(id=rid, result=dict(data=[]))
