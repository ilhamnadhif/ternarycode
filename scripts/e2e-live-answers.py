"""Exercise the desktop question editor with signed-in Codex. Uses real quota."""
import argparse
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--multi", action="store_true", help="Check Enter across steps and combined selections")
args = parser.parse_args()

app = Path(__file__).resolve().parents[1] / "target/debug/ternarycode"
work = Path(tempfile.mkdtemp(prefix="tc-live-answers-")).resolve()
print(work, flush=True)
project, data = work / "answers", work / "data"
project.mkdir()
data.mkdir()
subprocess.run(["git", "init", "-q", str(project)], check=True)
settings = dict(skip_permissions=[], failover=dict(mode="manual"),
                profiles=[dict(id="live", name="Live", agent="codex", enabled=True, use_default_auth=True)],
                presets=[dict(id="codex", name="Codex", agent="codex", command=shutil.which("codex"))])
(data / "settings.json").write_text(json.dumps(settings))
steps = ["sleep 1100", f"action add-project {project}", "sleep 1400", "action run codex",
         "wait-chat-ready", "wait-shown chat-composer", "click chat-trigger-model",
         "wait-shown chat-model:gpt-6-luna", "click chat-model:gpt-6-luna", "sleep 1300",
         "click chat-trigger-effort", "wait-shown chat-effort-low", "click chat-effort-low",
         "sleep 1200"]
if args.multi:
    key = "Violet-" + secrets.token_hex(4)
    prompt = ("No tools. Return these six lines in order, no preamble or code fences. Replace each pipe with a newline. "
              "Which color?|[1] Red|[2] Blue|Which features?|[1] Files|[2] Search "
              "Next turn, copy both answers exactly as typed after the em dashes, even for custom colors. "
              "Put one answer on each line without question numbers.")
    steps += [f"chat-send {prompt}", "wait-chat-state question", "wait-shown chat-q-custom",
              "click chat-q-custom", f"keys {key}", "key enter", "sleep 900",
              "click chat-q-opt-1", "click chat-q-custom", "keys Text", "sleep 700", "shot multi",
              "key enter", "wait-chat-state running",
              f"expect-chat-contains 1. Which color? — {key}\\n2. Which features? — Search, Text",
              f"wait-chat-reply {key}", "wait-chat-reply Search, Text", "shot done", "quit"]
else:
    key = "12 " + secrets.token_hex(4)
    prompt = ("Do not call any tools. Reply with exactly three lines of plain text, no formatting or preamble. "
              "First line: Which color? Second line: [1] Red Third line: [2] Blue "
              "On my next turn echo my answer verbatim prefixed by Received plus a space.")
    steps += [f"chat-send {prompt}", "wait-chat-state running", "chat-send Keep this queued",
              "wait-chat-state question", "wait-shown chat-q-custom", "expect-chat-queued 1",
              "click chat-composer", "keys unsent draft", "sleep 500", "shot question",
              "click chat-q-custom", "key enter", "sleep 300", "expect-shown chat-q-custom",
              "click chat-q-custom", f"keys {key}", "sleep 500", "shot typed", "expect-chat-queued 1",
              "expect-chat-composer unsent draft", "click chat-q-custom-submit", f"wait-chat-reply Received {key}",
              "expect-chat-composer unsent draft", "expect-chat-queued 1", "wait-shown chat-queue-resume",
              "shot replied", "click chat-queue-resume", "wait-chat-state idle", "expect-chat-queued 0", "quit"]
env = {k:v for k,v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_SHOT_DIR=str(work),
           TERNARYCODE_DEV_SCRIPT=";; ".join(steps), TERNARYCODE_DEV_WAIT="38", TERNARYCODE_DEV_FAIL_FAST="1")
with (work / "log").open("w") as out:
    result = subprocess.run([app], cwd=project, stdout=out, stderr=out, env=env, timeout=135)
log = (work / "log").read_text(errors="replace")
assert result.returncode == 0 and "DEVTEST DONE" in log and "DEVTEST FAIL" not in log
print("PASS: multi-step answers" if args.multi else "PASS: custom answer, draft and pending queue")
