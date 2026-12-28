"""Check session menu contrast and branch availability with signed-in Codex. Uses real quota."""
import argparse
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--light", action="store_true", help="Use light mode")
args = parser.parse_args()

app = Path(__file__).resolve().parents[1] / "target/debug/ternarycode"
work = Path(tempfile.mkdtemp(prefix="tc-live-menu-")).resolve()
print(work, flush=True)
project, data = work / "answers", work / "data"
project.mkdir()
data.mkdir()
subprocess.run(["git", "init", "-q", str(project)], check=True)
settings = dict(theme="light" if args.light else "dark", skip_permissions=[], failover=dict(mode="manual"),
                profiles=[dict(id="live", name="Live", agent="codex", enabled=True, use_default_auth=True)],
                presets=[dict(id="codex", name="Codex", agent="codex", command=shutil.which("codex"))])
(data / "settings.json").write_text(json.dumps(settings))
steps = ["sleep 1100", f"action add-project {project}", "sleep 1400", "action run codex",
         "wait-chat-ready", "wait-shown chat-composer", "click chat-trigger-model",
         "wait-shown chat-model:gpt-6-luna", "click chat-model:gpt-6-luna", "sleep 1300",
         "click chat-trigger-effort", "wait-shown chat-effort-low", "click chat-effort-low",
         "sleep 1200"]
menu = ["right-click session-pane:2", "wait-shown session-new-branch", "sleep 350"]
key = "Check" + secrets.token_hex(4)
steps += menu + ["expect-shown session-branch-unavailable", "shot empty", "key esc", "sleep 400",
                 f"chat-send Reply with exactly {key} and no other text. No tools.", "wait-chat-state running"]
steps += menu + ["expect-shown session-branch-unavailable", "shot busy", "key esc", f"wait-chat-reply {key}"]
steps += menu + ["expect-hidden session-branch-unavailable", "shot ready", "click session-new-branch",
                 "wait-shown session-pane:3", "quit"]
env = {k:v for k,v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_SHOT_DIR=str(work),
           TERNARYCODE_DEV_SCRIPT=";; ".join(steps), TERNARYCODE_DEV_WAIT="38", TERNARYCODE_DEV_FAIL_FAST="1")
with (work / "log").open("w") as out:
    result = subprocess.run([app], cwd=project, stdout=out, stderr=out, env=env, timeout=135)
log = (work / "log").read_text(errors="replace")
assert result.returncode == 0 and "DEVTEST DONE" in log and "DEVTEST FAIL" not in log
print("PASS: session menu", settings["theme"])
