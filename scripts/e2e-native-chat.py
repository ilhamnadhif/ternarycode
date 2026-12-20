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
if provider == "agy" and "models" in sys.argv:
    print("gemini-4-hydrogen-low\tGemini Hydrogen (Low)")
    sys.exit(0)
if provider in ("claude", "agy") and "--help" in sys.argv:
    print("Commands:\n  mcp\n  --model <name>\n  --dangerously-skip-permissions")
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
        elif req.get("type") == "user" and "Review layout" in line:
            assert "--input-format" in sys.argv and "TC_WORKER_TASK" not in os.environ
            question = team("agent_ask", question="Which layout should I inspect?", wait_seconds=0)
            while question["pending"]:
                question = team("agent_ask", question_id=question["question_id"], wait_seconds=5)
            assert question["answer"] == "Sidebar"
            team("agent_report", state="done", message="Reviewed layout")
            emit(type="assistant", message=dict(content=[dict(type="text", text="TREE-WORKER")]))
            emit(type="result", subtype="success", result="TREE-WORKER", is_error=False)
    elif provider == "agy":
        if method == "initialize":
            emit(jsonrpc="2.0", id=rid, result=dict(protocolVersion=1, agentCapabilities=dict(loadSession=True)))
        elif method in ("session/new", "session/load"):
            options = [dict(id="model", currentValue="gemini-hydrogen",
                            options=[dict(value="gemini-hydrogen", name="Gemini Hydrogen")]),
                       dict(id="effort", currentValue="high", options=[dict(value="low"), dict(value="high")])]
            emit(jsonrpc="2.0", id=rid, result=dict(sessionId="test-agy", configOptions=options))
        elif method == "session/set_config_option":
            if req["params"]["configId"] == "effort":
                options[1]["currentValue"] = req["params"]["value"]
            emit(jsonrpc="2.0", id=rid, result=dict(configOptions=options))
        elif method == "session/prompt":
            if "Check the badge" in line or "Follow up" in line:
                assert options[1]["currentValue"] == "low"
            assert "acp" in sys.argv and "TC_WORKER_TASK" not in os.environ
            if Path(__file__).parent.name == "fakeagy":
                blocks = req["params"]["prompt"]
                assert len(blocks) == 1 and blocks[0]["type"] == "text"
                assert "--dangerously-skip-permissions" in sys.argv
                Path(__file__).with_name("prompt.txt").write_text(blocks[0]["text"])
            answer = "AGY-SECOND" if "Follow up" in line else "AGY-FIRST"
            emit(jsonrpc="2.0", method="session/update", params=dict(sessionId="test-agy", update=dict(
                sessionUpdate="agent_message_chunk", content=dict(type="text", text=answer))))
            emit(jsonrpc="2.0", id=rid, result=dict(stopReason="end_turn"))
        elif rid is not None:
            emit(jsonrpc="2.0", id=rid, result={})
    elif method == "initialize":
        emit(id=rid, result=dict(userAgent="codex-fixture"))
    elif method == "model/list":
        if limit_test:
            default = "gpt-6-luna" if account.name == "two" else "gpt-6.3-astra"
            names = ["gpt-6-luna"] if (account / "luna-only").exists() else ["gpt-6-luna", "gpt-6.3-astra"]
            catalog = dict(data=[dict(id=name, displayName=name, isDefault=(name == default),
                defaultReasoningEffort="low" if account.name == "two" else "high",
                supportedReasoningEfforts=[dict(reasoningEffort=e) for e in ("low", "high")])
                for name in names])
            if account.name == "two":
                # Exercise the race where resume succeeds before model discovery.
                deferred_catalog = dict(id=rid, result=catalog)
            else:
                emit(id=rid, result=catalog)
        else:
            emit(id=rid, result=dict(data=[dict(id="test-codex", displayName="Test Codex",
                supportedReasoningEfforts=[dict(reasoningEffort=e) for e in ("low", "high")])]))
    elif method in ("thread/start", "thread/resume"):
        if limit_test and account.name == "one":
            rollout.parent.mkdir(parents=True, exist_ok=True)
            rollout.write_text(json.dumps(dict(type="session_meta", payload=dict(id=session, cwd=os.getcwd()))) + "\n")
        if limit_test and account.name == "two":
            assert method == "thread/resume" and req["params"]["threadId"] == session and rollout.exists()
            assert req["params"]["model"] == "gpt-6.3-astra"
        emit(id=rid, result=dict(thread=dict(id=req["params"].get("threadId", session))))
        if limit_test and account.name == "two":
            emit(**deferred_catalog)
    elif method is None and rid in (701, 702, 703):
        if rid == 701:
            assert req["result"]["answers"]["format"]["answers"] == ["JSON"]
        else:
            assert req["result"]["decision"] == ("accept" if rid == 702 else "decline")
        emit(method="item/agentMessage/delta", params=dict(delta=f"Resolved {rid}"))
        emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
    elif method == "turn/start":
        emit(method="turn/started", params=dict(turn=dict(id="t1")))
        if "inbox-question" in line:
            question = dict(id="format", header="Format", question="Format: choose one",
                            options=[dict(label="JSON"), dict(label="TOML")])
            emit(id=701, method="item/tool/requestUserInput", params=dict(questions=[question]))
            time.sleep(1.5)
            emit(method="thread/name/updated", params=dict(threadName="Renamed while waiting"))
            continue
        if "inbox-allow" in line or "inbox-deny" in line:
            emit(id=702 if "inbox-allow" in line else 703, method="item/commandExecution/requestApproval",
                 params=dict(command="echo proceed?"))
            continue
        if "inbox-failure" in line:
            time.sleep(1)
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="failed", error=dict(message="Turn failed"))))
            continue
        if "hold-for-close-audit" in line:
            time.sleep(2)
        if "change the subject" in line:
            emit(method="thread/name/updated", params=dict(threadName="Different provider title"))
        if limit_test and account.name == "one":
            time.sleep(1.4)
            emit(method="model/rerouted", params=dict(toModel="gpt-6-luna"))
            error = dict(message="Your workspace is out of credits. Ask your workspace owner to refill in order to continue.")
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="failed", error=error)))
            continue
        if limit_test:
            assert account.name == "two" and "conversation_handoff" not in line
            params = req["params"]
            settings = params["collaborationMode"]["settings"]
            # Only an explicit send after choosing Luna should deliver the draft.
            manual = (account / "luna-only").exists()
            assert ("unsent draft" in line) == manual
            assert params["model"] == settings["model"] == ("gpt-6-luna" if manual else "gpt-6.3-astra")
            assert params["effort"] == settings["reasoning_effort"] == "high"
        if "agy fixture" in line:
            team("agent_providers", provider="antigravity")
            team("agent_models", provider="antigravity", query="hydrogen low")
            child = team("agent_spawn", provider="antigravity", model="gemini-4-hydrogen-low",
                         tasks=[dict(title="Agy test", prompt="Check the badge")])["created"][0]
            emit(method="item/agentMessage/delta", params=dict(delta=f"Agy ready {child}"))
        if "agy follow" in line:
            row = team("agent_status")["workers"][0]
            assert row["control"] == "parent" and row["can_send"], row["state"]
            team("agent_send", id=row["id"], prompt="Follow up")
            emit(method="item/agentMessage/delta", params=dict(delta="Follow-up sent"))
        if "tree fixture" in line:
            # The parent is a native app-server without a PTY. Its child uses native stream-json.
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
