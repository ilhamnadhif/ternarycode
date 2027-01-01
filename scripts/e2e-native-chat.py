#!/usr/bin/env python3
"""Local protocol fixtures. No credentials, network or provider calls."""
import base64
import json
import os
import re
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
        # Tool execution errors arrive as MCP text on stdout, protocol errors on stderr.
        detail = response.stdout or response.stderr
        raise RuntimeError(f"{name} failed: {detail.decode()[:300]}")
    return json.loads(response.stdout)


provider = os.path.basename(sys.argv[0])
if provider == "codex" and sys.argv[1:] == ["debug", "models"]:
    emit(models=[dict(slug="test-codex", supports_tool_calls=True)])
    sys.exit(0)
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
compact_test = limit_test and (account.parent / "compact-test").exists()
session = "11111111-2222-3333-4444-666666666666" if compact_test else "11111111-2222-3333-4444-555555555555"
rollout = account / "sessions" / "2026" / "12" / "02" / f"rollout-2026-12-02T00-00-00-{session}.jsonl"


def failover_turn(provider, req, line):
    here = Path(__file__).parent
    if profile == "first":
        assert "fix checkout" in line and "unsent-783" not in line
        deadline = time.monotonic() + 20
        while not (here / "fire").exists():
            assert time.monotonic() < deadline
            time.sleep(.05)
        (here / "limited").touch()
        reply = "Prior work: test fixture. API_KEY=private-fixture-value"
        error = {"claude": "You've hit your limit", "codex": "Your workspace is out of credits.",
                 "agy": "Individual quota reached"}[provider]
    else:
        assert profile == "second" and "unsent-783" not in line
        assert "private-fixture-value" not in line
        if same:
            assert "conversation_handoff" not in line
            key = "CODEX_HOME" if provider == "codex" else "CLAUDE_CONFIG_DIR"
            assert Path(os.environ[key]).resolve() == (here.parent / "second").resolve()
        else:
            assert "conversation_handoff" in line and "fix checkout" in line and "Prior work" in line
        reply, error = "Transfer verified", None
    if provider == "claude":
        emit(type="assistant", message=dict(content=[dict(type="text", text=reply)]))
        emit(type="result", subtype="error_during_execution" if error else "success",
             result=error or reply, is_error=bool(error))
    elif provider == "codex":
        emit(method="turn/started", params=dict(turn=dict(id="t1")))
        emit(method="item/agentMessage/delta", params=dict(delta=reply))
        turn = dict(id="t1", status="completed")
        if error:
            turn.update(status="failed", error=dict(message=error))
        emit(method="turn/completed", params=dict(turn=turn))
    else:
        emit(jsonrpc="2.0", method="session/update", params=dict(sessionId="test-agy", update=dict(
            sessionUpdate="agent_message_chunk", content=dict(type="text", text=reply))))
        if error:
            emit(jsonrpc="2.0", id=req["id"], error=dict(code=-32000, message=error))
        else:
            emit(jsonrpc="2.0", id=req["id"], result=dict(stopReason="end_turn"))


matrix = os.environ.get("TC_TEST_FAILOVER")
if matrix:
    profile = os.environ["TC_AGENT_PROFILE"]
    same = matrix.split("-")[1] == matrix.split("-")[2]
    if profile == "second":
        Path(__file__).with_name("target-started").touch()
        if matrix.endswith("-rollback"):
            sys.exit(17)
        if same and provider == "claude":
            assert sys.argv[sys.argv.index("--resume") + 1] == "test-claude"
queue_steps = []
for line in sys.stdin:
    req = json.loads(line)
    method, rid = req.get("method"), req.get("id")
    if matrix:
        if profile == "second" and same and method in ("thread/start", "thread/resume"):
            assert method == "thread/resume" and req["params"]["threadId"] == session
        if method in ("turn/start", "session/prompt") or req.get("type") == "user":
            failover_turn(provider, req, line)
            continue
    if os.environ.get("TC_TEST_MANAGE") and (method in ("turn/start", "session/prompt") or req.get("type") == "user"):
        assert "must not run" not in line
        if "ongoing" in line:
            time.sleep(60)
        if "story " in line:
            assert "$HOME" in line
            if provider == "codex":
                assert req["params"]["model"] == "gpt-luna" and req["params"]["effort"] == "max"
            time.sleep(.55)
            team("agent_report", state="done", message="finished " + ("1" if "story 1" in line else "2"))
            if provider == "claude":
                emit(type="assistant", message=dict(content=[dict(type="text", text="Story ready")]))
                emit(type="result", subtype="success", result="Story ready", is_error=False)
        if "follow up" in line:
            team("agent_report", state="done", message="received")
    if provider == "claude":
        if req.get("type") == "control_request":
            sid = sys.argv[sys.argv.index("--resume") + 1] if "--resume" in sys.argv else "test-claude"
            if os.environ.get("TERNARYCODE_DEV_CHAT_BIN", "").endswith("/usage/native"):
                root = Path(os.environ["CLAUDE_CONFIG_DIR"])
                path = root / "projects" / re.sub("[^a-zA-Z0-9]", "-", os.getcwd())
                if "--resume" not in sys.argv:
                    sid = "test-" + root.name
                else:
                    assert (path / f"{sid}.jsonl").exists()
            emit(type="system", subtype="init", session_id=sid)
            emit(type="control_response", response=dict(
                request_id=req["request_id"], subtype="success", response={}))
        elif req.get("type") == "user" and os.environ.get("TC_TEST_PICKER"):
            if "next request" in line:
                assert "conversation_handoff" not in line
                reply = "No repeat"
            else:
                assert line.count("<conversation_handoff ") == 1 and "Codex (" in line
                assert "Original session resumed" in line and "unsent draft" in line
                reply = "Received Codex context"
            emit(type="assistant", message=dict(content=[dict(type="text", text=reply)]))
            emit(type="result", subtype="success", result=reply, is_error=False)
        elif req.get("type") == "user" and "handoff-marker" in line:
            time.sleep(.6)
            emit(type="result", subtype="error_during_execution", result="Rate limit reached", is_error=True)
        elif req.get("type") == "user" and "check login" in line:
            assert root.name in ("personal", "work")
            path.mkdir(parents=True, exist_ok=True)
            (path / f"{sid}.jsonl").write_text(line)
            reply = f"CLAUDE-ROOT:{root.name}"
            emit(type="assistant", message=dict(content=[dict(type="text", text=reply)]))
            emit(type="result", subtype="success", result=reply, is_error=False)
        elif req.get("type") == "user" and "Check export format" in line:
            question = dict(header="Format", question="Which export format?", options=[
                dict(label="PDF", description="Print"), dict(label="HTML", description="Web")])
            emit(type="control_request", request_id="export-choice", request=dict(
                subtype="can_use_tool", tool_name="AskUserQuestion", input=dict(questions=[question])))
        elif req.get("type") == "control_response" and req["response"]["request_id"] == "export-choice":
            answers = req["response"]["response"]["updatedInput"]["answers"]
            assert list(answers.values()) == ["HTML"]
            team("agent_report", state="done", message="Export format confirmed")
            emit(type="assistant", message=dict(content=[dict(type="text", text="Selected HTML")]))
            emit(type="result", subtype="success", result="Selected HTML", is_error=False)
        elif req.get("type") == "user" and "workflow fixture" in line:
            assert req.get("origin") == {"kind":"human"}
            assert "--disallowedTools" not in sys.argv
            assert not team("agent_status")["workers"]
            emit(type="assistant", message=dict(content=[dict(type="tool_use", name="Workflow",
                id="wf", input=dict(name="Review project"))]))
            emit(type="system", subtype="task_started", task_id="workflow-1", task_type="local_workflow",
                 tool_use_id="wf", workflow_name="Review project", run_id="wf-run")
            emit(type="user", message=dict(content=[dict(type="tool_result", tool_use_id="wf", content="launched")]))
            # Wait for the app to observe the launch before probing the inherited channel.
            for _ in range(30):
                try:
                    team("agent_status")
                except RuntimeError as err:
                    assert "provider subagents" in str(err)
                    break
                time.sleep(0.05)
            else:
                raise AssertionError("Workflow did not take ownership")
            try:
                team("agent_spawn", provider="claude", tasks=[dict(title="Not allowed")])
            except RuntimeError as err:
                assert "provider subagents" in str(err)
            else:
                raise AssertionError("Native sessions cannot create managed workers")
            emit(type="system", subtype="task_started", task_id="check", task_type="local_agent",
                 description="Audit layout", parent_task_id="workflow-1", spawn_depth=2)
            emit(type="system", subtype="task_progress", task_id="check", last_tool_name="Read",
                 usage=dict(total_tokens=2300, duration_ms=2300))
            emit(type="assistant", agent_id="check", message=dict(model="small", content=[dict(type="text",text="Child private")]))
            emit(type="system", subtype="task_notification", task_id="check", status="completed", summary="Layout reviewed")
            emit(type="system", subtype="task_notification", task_id="workflow-1", run_id="wf-run",
                 status="completed", summary="Review ready")
            for _ in range(30):
                try:
                    assert not team("agent_status")["workers"]
                    break
                except RuntimeError as err:
                    assert "provider subagents" in str(err)
                    time.sleep(0.05)
            else:
                raise AssertionError("Completed workflow still blocks managed work")
            emit(type="assistant", message=dict(content=[dict(type="text",text="Parent response")]))
            emit(type="result", subtype="success", result="Parent response", is_error=False)
        elif req.get("type") == "user" and "hold managed child" in line:
            emit(type="assistant", message=dict(content=[dict(type="text",text="Working until interrupted")]))
            continue
        elif req.get("type") == "user" and "attempt nested task" in line:
            assert "--disallowedTools" in sys.argv and os.environ.get("CLAUDE_CODE_DISABLE_WORKFLOWS") == "1"
            assert "origin" not in req
            emit(type="system", subtype="task_started", task_id="unauthorized", task_type="local_workflow",
                 description="Unauthorized workflow")
            emit(type="result", subtype="success", result="Must not succeed", is_error=False)
        elif req.get("type") == "user" and "Review layout" in line:
            assert "--input-format" in sys.argv and "TC_WORKER_TASK" not in os.environ
            time.sleep(1.2)  # Let the parent finish and leave an unsent draft.
            question = team("agent_ask", question="Which layout should I inspect?", wait_seconds=0)
            while question["pending"]:
                question = team("agent_ask", question_id=question["question_id"], wait_seconds=5)
            assert question["answer"] == "Sidebar"
            team("agent_report", state="done", message="Reviewed layout")
            result = "TREE-WORKER"
            if os.environ.get("TC_LONG_TRANSCRIPT"):
                result += "\n\n" + "\n".join(f"- Reviewed row {n}" for n in range(26))
            emit(type="assistant", message=dict(content=[dict(type="text", text=result)]))
            emit(type="result", subtype="success", result=result, is_error=False)
    elif provider in ("agy", "opencode"):
        if method == "initialize":
            emit(jsonrpc="2.0", id=rid, result=dict(protocolVersion=1, agentCapabilities=dict(loadSession=True)))
        elif method in ("session/new", "session/load"):
            options = [dict(id="model", currentValue="gemini-hydrogen",
                            options=[dict(value="gemini-hydrogen", name="Gemini Hydrogen")]),
                       dict(id="effort", currentValue="high", options=[dict(value="low"), dict(value="high")])]
            if os.environ.get("TC_TEST_MANAGE") and os.environ["TERNARYCODE_PANE"] == "6":
                options[1] = dict(id="effort", currentValue="low", options=[dict(value="low")])
            emit(jsonrpc="2.0", id=rid, result=dict(sessionId="test-agy-" + os.environ.get("TERNARYCODE_PANE","") if os.environ.get("TC_TEST_MANAGE") else "test-agy", configOptions=options))
        elif method == "session/set_config_option":
            if req["params"]["configId"] == "effort" and len(options[1]["options"]) > 1:
                options[1]["currentValue"] = req["params"]["value"]
            emit(jsonrpc="2.0", id=rid, result=dict(configOptions=options))
        elif method == "session/prompt":
            assert provider != "opencode", "Preview must not send a prompt"
            if "confirm selection" in line:
                assert options[1]["currentValue"] == "high"
                assert "--dangerously-skip-permissions" not in sys.argv
            if "Check the badge" in line or "Follow up" in line:
                assert options[1]["currentValue"] == "low"
            assert "acp" in sys.argv and "TC_WORKER_TASK" not in os.environ
            if Path(__file__).parent.name == "fakeagy":
                blocks = req["params"]["prompt"]
                assert len(blocks) == 1 and blocks[0]["type"] == "text"
                assert "--dangerously-skip-permissions" in sys.argv
                Path(__file__).with_name("prompt.txt").write_text(blocks[0]["text"])
            answer = "AGY-SECOND" if "Follow up" in line else "AGY-FIRST"
            emit(jsonrpc="2.0", method="session/update", params=dict(sessionId=req["params"]["sessionId"], update=dict(
                sessionUpdate="agent_message_chunk", content=dict(type="text", text=answer))))
            emit(jsonrpc="2.0", id=rid, result=dict(stopReason="end_turn"))
        elif rid is not None:
            emit(jsonrpc="2.0", id=rid, result={})
    elif method == "initialize":
        emit(id=rid, result=dict(userAgent="codex-fixture"))
    elif method == "model/list" and account.parent.name == "automation-cli":
        emit(id=rid, result=dict(data=[dict(id="fixture-model", displayName="Fixture Model",
             supportedReasoningEfforts=[dict(reasoningEffort="high")])]))
    elif method == "model/list" and os.environ.get("TC_TEST_MANAGE"):
        emit(id=rid, result=dict(data=[dict(id="gpt-luna", displayName="GPT Luna",
            supportedReasoningEfforts=[dict(reasoningEffort="max")])]))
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
        resumed = method == "thread/resume" and req["params"]["threadId"] == session
        if account.parent.name == "Agent Homes":
            selected = req["params"].get("threadId", "new")
            if selected != "new":
                assert method == "thread/resume"
                assert (account / "sessions" / "2026" / "12" / "01" / f"rollout-{selected[3:]}.jsonl").exists()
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
            if os.environ.get("TC_LONG_CARD"):
                team("agent_report", state="done", message="Decline received")
        emit(method="item/agentMessage/delta", params=dict(delta=f"Resolved {rid}"))
        emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
    elif method == "turn/steer":
        assert req["params"]["expectedTurnId"] == "t1"
        text = req["params"]["input"][0]["text"]
        if text == "JSON":
            emit(id=rid, result=dict(turnId="t1"))
            emit(method="item/agentMessage/delta", params=dict(delta="JSON selected"))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
        elif text == "reject update":
            emit(id=rid, error=dict(code=-1, message="Simulated rejection"))
        else:
            assert text in ("live update", "button update", "queued update")
            queue_steps.append(text)
            emit(id=rid, result=dict(turnId="t1"))
            emit(method="item/agentMessage/delta", params=dict(delta=f"Applied {text}"))
    elif method == "turn/interrupt":
        assert req["params"]["turnId"] == "t1"
        emit(id=rid, result={})
        emit(method="turn/completed", params=dict(turn=dict(id="t1", status="interrupted")))
    elif method == "thread/compact/start" and compact_test:
        assert req["params"]["threadId"] == session
        marker = account / "compact-called"
        assert not marker.exists()
        marker.write_text("requested")
        error = dict(message="Error running remote compact task: Your workspace is out of credits. Ask your workspace owner to refill in order to continue.")
        if account.name == "one":
            time.sleep(1.4)
            emit(id=rid, result={})
            emit(method="error", params=dict(error=error, willRetry=False))
            emit(method="turn/completed", params=dict(turn=dict(id="c1", status="failed", error=error)))
        else:
            emit(id=rid, result={})
            emit(method="thread/compacted", params=dict(threadId=session))
            emit(method="turn/completed", params=dict(turn=dict(id="c2", status="completed")))
            marker.write_text("compacted")
    elif method == "turn/start":
        if os.environ.get("TC_RESTART_FIXTURE"):
            # Same wire structure as a real Codex rollout. The final tool record
            # is larger than the previous history window.
            folder = Path(os.environ["TERNARYCODE_AGENT_HOME"]) / ".codex/sessions/2026/12/02"
            folder.mkdir(parents=True, exist_ok=True)
            content = []
            for part in req["params"]["input"]:
                if part["type"] == "localImage":
                    path = Path(part["path"])
                    data = base64.b64encode(path.read_bytes()).decode()
                    content.extend([dict(type="input_text", text=f'<image name=[Image #1] path="{path}">'),
                                    dict(type="input_image", image_url="data:image/png;base64," + data),
                                    dict(type="input_text", text="</image>")])
                else:
                    content.append(dict(type="input_text", text=part["text"]))
            with (folder / rollout.name).open("a") as log:
                def record(**payload):
                    log.write(json.dumps(dict(type="response_item", payload=payload)) + "\n")
                record(type="message", role="user", content=content)
                if "wait-for-branch-stop" not in line:
                    record(type="message", role="assistant", content=[dict(type="output_text", text="Native chat reply")])
                record(type="function_call_output", output="x" * 1200000)
        if "delayed start fixture" in line:
            time.sleep(2)
            emit(method="turn/started", params=dict(turn=dict(id="t1")))
            continue
        if "reject turn fixture" in line:
            time.sleep(1)
            emit(id=rid, error=dict(code=-1, message="Rejected turn fixture"))
            continue
        if compact_test:
            assert account.name == "one" and "initial message" in line
            emit(method="turn/started", params=dict(turn=dict(id="t1")))
            emit(method="item/agentMessage/delta", params=dict(delta="Ready to compact"))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
            continue
        emit(method="turn/started", params=dict(turn=dict(id="t1")))
        if os.environ.get("TC_TEST_PICKER") and "unsent draft" in line:
            assert resumed and "conversation_handoff" not in line
            emit(method="item/agentMessage/delta", params=dict(delta="Original session resumed"))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
            continue
        if "queue file edited" in line:
            images = [Path(item["path"]).name for item in req["params"]["input"] if item["type"] == "localImage"]
            assert images == ["icon-180.png"], images
            queue_steps.append("file")
        if "queue final" in line:
            assert queue_steps == ["live update", "button update", "queued update", "file"], queue_steps
            emit(method="item/agentMessage/delta", params=dict(delta="Queue order verified"))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
            continue
        if account.parent.name == "automation-cli":
            assert account.name == "second" and "Check this project" in line
            assert req["params"]["model"] == "fixture-model" and req["params"]["effort"] == "high"
            (account / "result").write_text("live\n")
        if os.environ.get("TERNARYCODE_DEV_CHAT_BIN", "").endswith("/monitor"):
            assert "conversation_handoff" in line and "handoff-marker" in line and "claude1" in line
            emit(method="item/agentMessage/delta", params=dict(delta="Handoff received"))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
            continue
        if "verify account" in line:
            assert "conversation_handoff" not in line
            emit(method="item/agentMessage/delta", params=dict(delta=f"{account.name} {selected}"))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
            continue
        if "panel-audit" in line:
            assert "unsent draft" not in line and "drop me.png" not in line
            if "panel-audit-editor" in line:
                assert "notes.txt" in line and "notes v1" in line
                delta = "Received editor selection"
            else:
                assert "The commit was stopped by git" in line
                delta = "Received commit failure"
            emit(method="item/agentMessage/delta", params=dict(delta=delta))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
            continue
        if "long question fixture" in line:
            question = dict(id="format", header="Format",
                            question=("The export will include all projects with their settings and session history. "
                                      "Choose JSON for a machine-readable export or TOML for a configuration file. "
                                      "You can change this preference later in settings. Which format would you like to use for this export?"),
                            options=[dict(label="JSON"), dict(label="TOML")])
            emit(id=704, method="item/tool/requestUserInput", params=dict(questions=[question], isBlocking=False))
            continue
        if "card-question" in line:
            question = dict(id="format", header="Format", question="Format: choose one",
                            options=[dict(label="JSON"), dict(label="TOML")])
            emit(id=701, method="item/tool/requestUserInput", params=dict(questions=[question]))
            time.sleep(1.5)
            emit(method="thread/name/updated", params=dict(threadName="Renamed while waiting"))
            continue
        if "unicode-case" in line:
            emit(method="item/agentMessage/delta", params=dict(
                delta="""| Penyimpanan | Terpakai | Tersisa |
| --- | ---: | ---: |
| 💾 Data | 80 GB | **10 GB** |
🟩🟩🟩🟩🟩🟩🟩🟩⬜ 88,9%   ████████░ 88,9%
简体中文 · 繁體中文 · 日本語 · 한국어
مرحباً بالعالم، المساحة المتبقية 10 GB
שלום עולם · नमस्ते दुनिया · สวัสดีชาวโลก
**Indonesia** 🇮🇩  👩🏽‍💻  ❤️  🔥  🚀  🤖  👍🏽  ✅
> 中文 [العربية](notes.txt) · `data` · ✓
```python
print("你好，世界！ 🌏")
```"""))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
            continue
        if "long-export-case" in line:
            emit(method="item/agentMessage/delta", params=dict(
                delta="Audit log\n" + "策略 ".join(["OK"] * 3200) + "\nExport ready [Data](export.csv)"))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
            continue
        if "rich-case" in line:
            emit(method="item/agentMessage/delta", params=dict(delta="Checking the build"))
            for n in range(65):
                item = dict(type="commandExecution", id=f"cmd{n}", command=f"echo {n}", status="completed", exitCode=0)
                emit(method="item/started", params=dict(item=item))
                emit(method="item/completed", params=dict(item=item))
            emit(method="item/agentMessage/delta", params=dict(
                delta="""## Release checks
> Review the **results** before publishing.
- [x] Build passed
- [ ] Verify on device
1. Inspect the diff
2. Run the tests
| Platform | Result | Time |
| --- | --- | ---: |
| macOS | Passed without warnings | 25s |
```js
const note = "<img src=x onerror=alert(1)>"; // literal
```
[Notes](notes.txt) ![Preview](proof.png)"""))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
            continue
        if match := re.search(r"link-case (\d+)", line):
            base = f"http://localhost:{match[1]}/"
            emit(method="item/agentMessage/delta", params=dict(
                delta=f"[Word Online]({base}?source=word&v=1#cite) and {base}?source=mendeley. [Notes](notes.txt)"))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
            continue
        if "card-allow" in line or "card-deny" in line:
            details = dict(command="echo proceed?")
            if os.environ.get("TC_LONG_CARD"):
                details = dict(command="echo " + "long argument " * 56, cwd=os.getcwd())
            emit(id=702 if "card-allow" in line else 703, method="item/commandExecution/requestApproval",
                 params=details)
            continue
        if "card-failure" in line:
            time.sleep(1)
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="failed", error=dict(message="Turn failed"))))
            continue
        if "branch spawn check" in line:
            try:
                team("agent_spawn", provider="antigravity", tasks=[dict(title="Nested task")])
            except RuntimeError as err:
                assert "Only the main session" in str(err)
            else:
                raise AssertionError("Branch started a worker")
            emit(method="item/agentMessage/delta", params=dict(delta="Branch spawn denied"))
        if "wait-for-branch-stop" in line:
            # No natural completion. The branch must receive turn/interrupt.
            continue
        if "hold-for-close-audit" in line:
            time.sleep(2)
        if "change the subject" in line:
            emit(method="thread/name/updated", params=dict(threadName="Different provider title"))
        if limit_test and account.name == "one":
            if (account / "hold-turn").exists():
                deadline = time.monotonic() + 40
                while not (account / "finish-turn").exists():
                    assert time.monotonic() < deadline, "Usage check never released the turn"
                    time.sleep(.05)
            else:
                time.sleep(1.4)
            # The local failure is anchored to a real provider turn on restart.
            with rollout.open("a") as log:
                log.write(json.dumps(dict(type="event_msg", payload=dict(type="user_message", message=req["params"]["input"][0]["text"]))) + "\n")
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
        if "tolong buka branch session cari berita di luar negeri" in line and "conversation_handoff" not in line:
            try:
                team("agent_spawn", provider="antigravity", tasks=[dict(title="Wrong type")])
            except RuntimeError as err:
                assert "manual only" in str(err) and "No session created" in str(err)
            else:
                raise AssertionError("A branch request created a read-only worker")
            for action in ("create", "list", "status", "send", "focus"):
                try:
                    team("agent_branch", action=action, id=4)
                except RuntimeError:
                    continue
                raise AssertionError("Unexpected agent access to manual branches")
            emit(method="item/agentMessage/delta", params=dict(delta="Manual branch only"))
        if "agy fixture" in line:
            team("agent_providers", provider="antigravity")
            catalog = team("agent_models", provider="antigravity", query="news research browser web search")
            assert catalog["matched"] == 0 and catalog["total"] == 1 and "full catalog" in catalog["next"]
            assert catalog["models"][0]["id"] == "gemini-4-hydrogen-low"
            child = team("agent_spawn", provider="antigravity", model="gemini-4-hydrogen-low",
                         tasks=[dict(title="Agy test", prompt="Check the badge")])["created"][0]
            emit(method="item/agentMessage/delta", params=dict(delta=f"Agy ready {child}"))
        if "agy follow" in line:
            row = team("agent_status")["workers"][0]
            assert row["control"] == "parent" and row["can_send"], row["state"]
            team("agent_send", id=row["id"], prompt="Follow up")
            emit(method="item/agentMessage/delta", params=dict(delta="Follow-up sent"))
        if "slot worker" in line:
            deadline = time.monotonic() + 35
            while not Path(os.environ["TC_SLOTS_GATE"]).exists():
                assert time.monotonic() < deadline
                time.sleep(.1)
            team("agent_report",state="done",message="Slot finished")
        if "slot capacity fixture" in line:
            def slots_spawn(n):
                team("agent_providers", provider="codex")
                team("agent_models", provider="codex", query="test-codex")
                return team("agent_spawn", provider="codex", model="test-codex",
                    tasks=[dict(title=f"Audit {i}", sandbox="read_only", prompt="slot worker") for i in range(n)])["created"]
            def wait_slots(count, state):
                deadline = time.monotonic()+25
                while True:
                    rows = team("agent_status")["workers"]
                    if sum(w["state"] == state for w in rows) == count:
                        return rows
                    assert time.monotonic() < deadline, [w["state"] for w in rows]
                    time.sleep(.15)
            assert len(slots_spawn(8)) == 8
            wait_slots(8, "working")
            ninth = slots_spawn(1)[0]
            assert next(w for w in wait_slots(8, "working") if w["id"] == ninth)["state"] == "queued"
            Path(os.environ["TC_SLOTS_GATE"]).touch()
            wait_slots(9,"done")
            assert len(slots_spawn(1)) == 1
            assert all(w["report"] == "Slot finished" for w in wait_slots(10,"done"))
            emit(method="item/agentMessage/delta", params=dict(delta="History releases slots"))
        if "verify child policy" in line:
            assert req["params"]["approvalPolicy"] == "never"
            assert req["params"]["sandboxPolicy"] == dict(type="workspaceWrite", networkAccess=False)
            team("agent_report", state="done", message="Sandbox preserved")
        if "approval fixture" in line or "noninteractive fixture" in line:
            silent = "noninteractive fixture" in line
            team("agent_providers", provider="codex")
            team("agent_models", provider="codex", query="test-codex")
            child = team("agent_spawn", provider="codex", model="test-codex",
                         tasks=[dict(title="Run tests", isolation="worktree", sandbox="workspace",
                                     prompt="verify child policy" if silent else "card-deny")])["created"][0]
            deadline = time.monotonic() + 12
            while True:
                row = next(r for r in team("agent_status")["workers"] if r["id"] == child)
                if silent and row.get("report") == "Sandbox preserved":
                    break
                if not silent and row.get("error") == "permission_required" and not row.get("approval_required"):
                    break
                assert time.monotonic() < deadline, row["state"]
                time.sleep(.1)
            emit(method="item/agentMessage/delta", params=dict(delta="Sandbox preserved" if silent else "Child stopped safely"))
        if "parent stop fixture" in line:
            team("agent_providers", provider="claude")
            team("agent_models", provider="claude", query="sonnet")
            child = team("agent_spawn", provider="claude", model="sonnet",
                         tasks=[dict(title="Long task", prompt="hold managed child")])["created"][0]
            deadline = time.monotonic() + 12
            while True:
                row = next(r for r in team("agent_status")["workers"] if r["id"] == child)
                if row["state"] == "working":
                    break
                assert time.monotonic() < deadline, row["state"]
                time.sleep(.1)
            emit(method="item/agentMessage/delta", params=dict(delta="Child ready for interruption"))
        if "verify parent stop" in line:
            row = team("agent_status")["workers"][0]
            assert row["state"] == "interrupted" and row["error"] == "parent_stopped", row["state"]
            assert not row["can_send"] and not row["job"]["pending"] and not row["job"]["resume"]
            emit(method="item/agentMessage/delta", params=dict(delta="Interruption confirmed"))
        if "delegation guard fixture" in line:
            assert "features.multi_agent=false" not in sys.argv
            team("agent_providers", provider="claude")
            team("agent_models", provider="claude", query="sonnet")
            child = team("agent_spawn", provider="claude", model="sonnet",
                         tasks=[dict(title="Guard", prompt="attempt nested task")])["created"][0]
            deadline = time.monotonic() + 12
            while True:
                row = next(r for r in team("agent_status")["workers"] if r["id"] == child)
                if row["error"] == "nested_delegation":
                    assert row["state"] == "failed"
                    break
                assert time.monotonic() < deadline, row["state"]
                time.sleep(.1)
            emit(method="item/agentMessage/delta", params=dict(delta="Blocked nested delegation"))
        if "tree fixture" in line:
            # The parent is a native app-server without a PTY. Its child uses native stream-json.
            team("agent_providers", provider="claude")
            team("agent_models", provider="claude", query="sonnet")
            child = team("agent_spawn", provider="claude", model="sonnet",
                         tasks=[dict(title="Layout audit", prompt="Review layout")])["created"][0]
            assert team("agent_status")["workers"][0]["control"] == "parent"
            for n in range(2):
                item = dict(type="collabAgentToolCall", id=f"call-{n}", tool="spawnAgent",
                            prompt=["Inspect panel spacing", "Check keyboard navigation"][n], receiverThreadIds=[f"agent-{n}"],
                            agentsStates={f"agent-{n}": dict(status="completed" if n == 0 else "running")})
                emit(method="item/started", params=dict(item=item))
                emit(method="item/completed", params=dict(item=item))
            emit(method="item/started", params=dict(threadId="agent-1", item=dict(type="commandExecution", command="PRIVATE")))
            emit(method="item/agentMessage/delta", params=dict(delta=f"Tree ready {child}"))
        if "export fixture" in line:
            row = team("agent_status")["workers"][0]
            assert row["can_send"]
            team("agent_send", id=row["id"], prompt="Check export format")
        if "choose HTML" in line:
            row = team("agent_status")["workers"][0]
            assert row["question"]["source"] == "chat"
            team("agent_answer", id=row["id"], question_id=row["question"]["question_id"], option=1)
        if "TernaryCode coordination event" in line and os.environ.get("TC_LONG_CARD"):
            assert any(w.get("report") == "Decline received" for w in team("agent_status")["workers"])
            emit(method="item/agentMessage/delta", params=dict(delta="Confirmed decline"))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
            continue
        if "TernaryCode coordination event. Child results or blockers" in line:
            row = team("agent_status")["workers"][0]
            assert row["control"] == "parent" and not row["question"]
            assert row["state"] == "unreported" and row["can_send"], row["state"]
            emit(method="item/agentMessage/delta", params=dict(delta="Child returned without a report"))
            emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
            continue
        if "TernaryCode coordination event" in line:
            row = team("agent_status")["workers"][0]
            if row["question"]["source"] == "chat":
                assert row["control"] == "parent" and "export format" in row["question"]["text"]
                emit(method="item/agentMessage/delta", params=dict(delta="Please choose PDF or HTML"))
                emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
                continue
            assert row["control"] == "parent" and row["question"]["text"] == "Which layout should I inspect?"
            assert "Which layout should I inspect?" not in line and "unsent draft" not in line
            team("agent_answer", id=row["id"], question_id=row["question"]["question_id"], answer="Sidebar")
            emit(method="item/agentMessage/delta", params=dict(delta="Parent answered"))
        emit(method="item/agentMessage/delta", params=dict(delta="Resumed on two" if limit_test else "Native chat reply"))
        emit(method="turn/completed", params=dict(turn=dict(id="t1", status="completed")))
    elif rid is not None:
        emit(id=rid, result=dict(data=[]))
