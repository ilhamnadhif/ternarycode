"""Run two signed-in Codex chats via the debug app. This consumes real quota."""
import json
import argparse
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--workflow", action="store_true")
workflow = parser.parse_args().workflow
APP = Path(__file__).resolve().parents[1] / "target/debug/ternarycode"
work = Path(tempfile.mkdtemp(prefix="tc-live-parent-")).resolve()
print(work, flush=True)
project, data = work / "parent", work / "data"
project.mkdir()
data.mkdir()
key = secrets.token_hex(4)
(project / "probe").write_text(key)
for args in [["init", "-q", "-b", "main"], ["add", "."],
             ["-c", "user.name=Test", "-c", "user.email=test@localhost", "commit", "-qm", "Base"]]:
    subprocess.run(["git", *args], check=True, cwd=project)
settings = dict(skip_permissions=[], browser_agents=True, failover=dict(mode="manual"),
                profiles=[dict(id="live", name="Live", agent="codex", enabled=True, use_default_auth=True)],
                presets=[dict(id="codex", name="Codex", agent="codex", command=shutil.which("codex"))])
(data / "settings.json").write_text(json.dumps(settings))
task = ("Use TernaryCode MCP agent_providers then agent_models and agent_spawn for exactly one native "
        "read-only child Codex session model gpt-6-luna effort low sandbox read_only titled Review. "
        f"Give it only this task: call agent_report state done with message {key} without touching files. "
        f"Monitor with agent_status. Keep child open. When reported reply only Verified{key}. No other work.")
if workflow:
    task = ("Use TernaryCode MCP agent_providers then agent_models and agent_spawn for exactly two native "
            "read-only child Codex sessions in ONE batch model gpt-6-luna effort low sandbox read_only both. "
            "First title Scan, prompt read file probe and call agent_report state done with only its content. "
            "Second title Check, depends_on [1], prompt only call agent_report state done with the first report exactly. "
            "Actually call all these MCP tools and poll agent_status until BOTH are done. Keep both children open. "
            "Do not inspect probe yourself. Reply only Verified followed by the reported code with no space.")
steps = ["sleep 1100", f"action add-project {project}", "sleep 1400", "action run codex",
         "wait-chat-ready", "wait-shown chat-composer", "click chat-trigger-model",
         "wait-shown chat-model:gpt-6-luna", "click chat-model:gpt-6-luna", "sleep 1300",
         "click chat-trigger-effort", "wait-shown chat-effort-low", "click chat-effort-low",
         "sleep 1200", "click chat-composer", f"keys {task}", "click chat-send",
         f"wait-chat-reply Verified{key}", "sleep 1000", "shot main", "click chat-subsessions",
         "wait-shown subsession:worker-5", "click subsession:worker-5", "sleep 900", "shot detail",
         "click open-worker:5", "wait-shown worker-control:5", "click worker-control:5",
         "wait-shown chat-composer", "shot manual", "click worker-control:5", "click worker-parent:5",
         "sleep 800", "quit"]
if workflow:
    at = steps.index("click open-worker:5")
    steps[at:at] = ["wait-shown workflow-node:7", "click workflow-node:7", "sleep 500", "shot dag",
                    "click workflow-compare:5", "wait-shown agent-compare-back", "sleep 700", "shot comparison",
                    "click agent-compare-back", "wait-shown workflow-node:5", "click workflow-node:5", "sleep 500"]
env = {k:v for k,v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_SHOT_DIR=str(work),
           TERNARYCODE_DEV_SCRIPT=";; ".join(steps), TERNARYCODE_DEV_WAIT="90", TERNARYCODE_DEV_FAIL_FAST="1")
with (work / "log").open("w") as out:
    result = subprocess.run([APP], cwd=project, stdout=out, stderr=out, env=env, timeout=175)
assert result.returncode == 0 and "DEVTEST DONE" in (work / "log").read_text()
ws = json.loads((data / "workspace.json").read_text())
child = next(p for pr in ws["projects"] for p in pr["panes"] if p["id"] == 5)
assert child["worker_job"]["report"] == key and child["chat"]["mode"] == "plan"
if workflow:
    second = next(p for pr in ws["projects"] for p in pr["panes"] if p["id"] == 7)
    assert second["worker_job"]["report"] == key and second["worker_job"]["dependencies"] == [5]
print("PASS: native parent and child via MCP, read-only sandbox and interactive sidebar")
