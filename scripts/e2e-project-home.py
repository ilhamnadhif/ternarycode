"""macOS desktop project home. Uses the real Codex CLI. --history sends one live prompt."""
import argparse
import json
import os
from pathlib import Path
import runpy
import secrets
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--history", metavar="CODEX_PROFILE")
parser.add_argument("--light", action="store_true")
args = parser.parse_args()
app = Path(__file__).resolve().parents[1] / "target/debug/ternarycode"
work = Path(tempfile.mkdtemp(prefix="tc-project-home-")).resolve()
print(work, flush=True)
project, data = work / "atlas-dashboard", work / "data"
project.mkdir()
data.mkdir()
subprocess.run(["git", "init", "-q", str(project)], check=True)
settings = dict(check_updates=False, theme="light" if args.light else "dark",
                window=[40, 70, 740 if args.light else 1240, 720])
steps = ["sleep 1100", f"action add-project {project}", "wait-shown project-home", "sleep 900",
         "expect-tab-count 0", "expect-alive 0", "shot empty"]
if args.history:
    profile = runpy.run_path(str(Path(__file__).with_name("e2e-native-live.py")))["settings"]([args.history])
    if profile["profiles"][0]["agent"] != "codex":
        parser.error("Choose a signed-in Codex profile")
    settings.update(profile)
    marker = "Atlas" + secrets.token_hex(4)
    steps += ["click home-agent", "wait-chat-ready", "expect-pane-avatar codex", "expect-tab-count 1",
              "click chat-trigger-model", "wait-shown chat-model:gpt-6-luna", "click chat-model:gpt-6-luna",
              "sleep 1200", "click chat-trigger-effort", "wait-shown chat-effort-low", "click chat-effort-low",
              "sleep 1000", f"chat-send Reply with exactly {marker}. No tools.", f"wait-chat-reply {marker}",
              "remember-chat-session", "click chat-composer", "action close-pane", "wait-shown home-session-1", "expect-tab-count 0",
              "sleep 1200", "shot recent", "restart-in-place", "sleep 1600", "wait-shown home-session-1",
              "expect-tab-count 0", "click home-agent", "wait-chat-ready", "click chat-history",
              "wait-shown chat-sess-History-1", "shot history", "key esc", "sleep 400", "click chat-composer", "action close-pane",
              "wait-shown home-session-1", "click home-search", "keys impossible", "wait-hidden home-session-1",
              "key cmd+a", f"keys {marker}", "wait-shown home-session-1", "expect-hidden home-session-2",
              "click home-session-1", "wait-chat-ready", "expect-same-chat-session", f"wait-chat-reply {marker}",
              "shot resumed", "quit"]
else:
    if not shutil.which("codex"):
        parser.error("The terminal test requires Codex CLI")
    # Exercise real foreground detection without logging in or submitting a prompt.
    (work / "cli").mkdir()
    steps += ["click home-terminal", "wait-pane-mode terminal", "sleep 1200", "expect-alive 1",
              "expect-tab-count 1", "expect-pane-avatar terminal", f"pane-input CODEX_HOME={work}/cli codex\\r",
              "wait-agent codex", "sleep 800", "expect-pane-avatar terminal", "shot manual",
              "sleep 1000", "restart-in-place", "sleep 1800", "wait-pane-mode terminal",
              "expect-pane-avatar terminal", "expect-tab-count 1", "shot restored", "quit"]
(data / "settings.json").write_text(json.dumps(settings))
env = {k:v for k,v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_SHOT_DIR=str(work),
           TERNARYCODE_DEV_SCRIPT=";; ".join(steps), TERNARYCODE_DEV_WAIT="34", TERNARYCODE_DEV_FAIL_FAST="1")
with (work / "log").open("w") as out:
    result = subprocess.run([app], cwd=project, stdout=out, stderr=out, env=env, timeout=150)
log = (work / "log").read_text(errors="replace")
if result.returncode or "DEVTEST DONE" not in log or "DEVTEST FAIL" in log:
    raise RuntimeError(f"Check {work / 'log'}")
saved, = json.loads((data / "workspace.json").read_text())["projects"]
if args.history:
    entry, = saved["recent_chats"]
    assert entry["id"] == saved["panes"][0]["chat"]["session_id"] and entry["profile_id"] == args.history
else:
    assert saved["panes"][0]["keep_terminal"]
print("PASS", log.count("DEVTEST PASS:"))
