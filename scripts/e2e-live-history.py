"""Measure real native Codex history layout, scrolling and restart using four low-effort turns."""
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile

app = Path(__file__).resolve().parents[1] / "target/debug/ternarycode"
work = Path(tempfile.mkdtemp(prefix="tc-live-history-")).resolve()
print(work, flush=True)
project, data = work / "answers", work / "data"
project.mkdir()
data.mkdir()
subprocess.run(["git", "init", "-q", str(project)], check=True)
settings = dict(theme="dark", check_updates=False, skip_permissions=[], failover=dict(mode="manual"),
                profiles=[dict(id="live", name="Live", agent="codex", enabled=True, use_default_auth=True)],
                presets=[dict(id="codex", name="Codex", agent="codex", command=shutil.which("codex"))])
(data / "settings.json").write_text(json.dumps(settings))
steps = ["sleep 1100", f"action add-project {project}", "sleep 1400", "action run codex",
         "wait-chat-ready", "wait-shown chat-composer", "click chat-trigger-model",
         "wait-shown chat-model:gpt-6-luna", "click chat-model:gpt-6-luna", "sleep 1300",
         "click chat-trigger-effort", "wait-shown chat-effort-low", "click chat-effort-low",
         "sleep 1200"]
for i in range(4):
    marker = "Ack" + secrets.token_hex(4)
    lines = "\\n".join(f"Entry {j + 300*i}: {j % 5} items" for j in range(300))
    prompt = f"No tools. Reply with exactly {marker} and nothing else. Here is a list for a UI load test.\\n{lines}"
    steps += [f"chat-send {prompt}", f"wait-chat-reply {marker}"]
steps += ["sleep 800", "log-mem long-chat", "frames 90 chat-bottom", "sleep 3500", "shot bottom",
          "scroll chat-feed-col 3800", "frames 90 chat-scroll", "sleep 3500", "shot scrolled",
          "remember-chat-session", "restart-in-place", "sleep 2100", "click session-pane:2",
          "wait-chat-ready", "expect-same-chat-session", f"wait-chat-reply {marker}",
          "log-mem restored", "frames 90 restored", "sleep 3500", "quit"]
env = {k:v for k,v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_SHOT_DIR=str(work),
           TERNARYCODE_DEV_SCRIPT=";; ".join(steps), TERNARYCODE_DEV_WAIT="38", TERNARYCODE_DEV_FAIL_FAST="1")
with (work / "log").open("w") as out:
    result = subprocess.run([app], cwd=project, stdout=out, stderr=out, env=env, timeout=240)
log = (work / "log").read_text(errors="replace")
assert result.returncode == 0 and "DEVTEST DONE" in log and "DEVTEST FAIL" not in log
assert log.count("DEVTEST FRAMES") == 3
for line in log.splitlines():
    if line.startswith(("DEVTEST FRAMES", "DEVTEST MEM")):
        print(line, flush=True)
print("PASS: 1200 lines, four signed-in Codex turns, same thread on restart")
