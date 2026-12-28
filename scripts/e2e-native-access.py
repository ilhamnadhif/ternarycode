"""Real native chat startup checks on macOS. The optional live reply needs an authenticated Copilot CLI."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("case", choices=["opencode", "copilot", "no-copilot", "no-op", "onboarding"])
parser.add_argument("--reply", action="store_true", help="Send one minimal live Copilot prompt using the CLI default")
parser.add_argument("--no-shots", action="store_true")
args = parser.parse_args()
case = args.case
if case.startswith("no-") and shutil.which(case[3:]):
    parser.error("The selected CLI is installed. Do not run the missing-CLI test.")
app = Path(__file__).resolve().parents[1] / "target/debug/ternarycode"
work = Path(tempfile.mkdtemp(prefix="tc-access-")).resolve()
print(work, flush=True)
repo, data = work / "repo", work / "data"
repo.mkdir()
data.mkdir()
provider = {"no-op":"codex", "no-copilot":"copilot", "onboarding":"codex"}.get(case, case)
profile = dict(id="live", name="Live", agent="codex", enabled=True, use_default_auth=True)
settings = dict(skip_permissions=[], check_updates=False, failover=dict(mode="manual"), profiles=[profile])
if case == "no-op":
    profile["api_key"] = "op://Private/Test/API key"
(data / "settings.json").write_text(json.dumps(settings))
preset = provider
steps = ["sleep 950", f"action add-project {repo}", "sleep 1350", f"action run {preset}"]
if case.startswith("no-"):
    description = "1Password CLI" if case == "no-op" else "copilot"
    steps += ["sleep 2500", "shot error", f"expect-chat-error {description}"]
else:
    steps += ["wait-chat-ready", f"expect-native-chat {provider}", "wait-shown chat-starter-2",
              "sleep 500", "shot ready", "click chat-starter-2", "sleep 350",
              "expect-chat-composer Explain how this codebase is organized.", "shot draft"]
    steps += ["click chat-trigger-model", "sleep 450", "expect-chat-picker-layout", "shot picker"]
    if case == "onboarding" and shutil.which("opencode"):
        steps += ["click chat-provider:opencode", "wait-chat-ready", "expect-native-chat opencode",
                  "expect-hidden session-pane:3", "expect-chat-composer Explain how this codebase is organized.",
                  "wait-shown chat-provider:codex", "click chat-provider:codex", "sleep 500", "wait-chat-ready",
                  "expect-native-chat codex", "expect-hidden session-pane:3", "expect-chat-composer Explain how this codebase is organized."]
if args.reply:
    if case != "copilot":
        parser.error("--reply requires copilot")
    steps += ["key esc", "sleep 500", "click chat-composer", "key cmd+a", "key backspace",
              "chat-send No tools. Reply with exactly READY42.", "wait-chat-reply READY42", "shot reply"]
if args.no_shots:
    steps = [s for s in steps if not s.startswith("shot ")]
steps.append("quit")
env = {k:v for k,v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_SHOT_DIR=str(work),
           TERNARYCODE_DEV_SCRIPT=";; ".join(steps), TERNARYCODE_DEV_WAIT="24", TERNARYCODE_DEV_FAIL_FAST="1")
with (work / "log").open("w") as log:
    result = subprocess.run([app], cwd=repo, stdout=log, stderr=log, env=env, timeout=70)
log_text = (work / "log").read_text(errors="replace")
if result.returncode or "DEVTEST DONE" not in log_text or "DEVTEST FAIL" in log_text:
    raise RuntimeError(f"Native access check failed. See {work / 'log'}")
print("PASS", case)
