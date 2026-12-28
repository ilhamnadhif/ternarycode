"""Exercise the desktop question editor with signed-in Codex. Uses real quota."""
import json
import argparse
import os
from pathlib import Path
import runpy
import secrets
import shutil
import subprocess
import tempfile
import uuid

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--case", choices=["answer", "long-answer", "answer-draft", "image", "queue-image", "custom",
                                       "queue-resume", "queue-stop"], default="answer")
parser.add_argument("--profile", help="Use a configured Codex CLI profile instead of the default login")
parser.add_argument("--no-shots", action="store_true")
parser.add_argument("--light", action="store_true")
parser.add_argument("--narrow", action="store_true")
parser.add_argument("--reopen", action="store_true", help="Check the same transcript after restarting the desktop")
args = parser.parse_args()
app = Path(__file__).resolve().parents[1] / "target/debug/ternarycode"
work = Path(tempfile.mkdtemp(prefix="tc-live-active-")).resolve()
print(work, flush=True)
project, data = work / "answers", work / "data"
project.mkdir()
data.mkdir()
subprocess.run(["git", "init", "-q", str(project)], check=True)
settings = dict(skip_permissions=[], failover=dict(mode="manual"),
                profiles=[dict(id="live", name="Live", agent="codex", enabled=True, use_default_auth=True)],
                presets=[dict(id="codex", name="Codex", agent="codex", command=shutil.which("codex"))])
if args.profile:
    # Reuse the live suite's profile checks without copying credentials into the fixture.
    settings = runpy.run_path(str(Path(__file__).with_name("e2e-native-live.py")))["settings"]([args.profile])
    if settings["profiles"][0]["agent"] != "codex":
        parser.error("A Codex profile is required")
settings["theme"] = "light" if args.light else "dark"
if args.narrow:
    settings["window"] = [40, 70, 900, 765]
(data / "settings.json").write_text(json.dumps(settings))
steps = ["sleep 1100", f"action add-project {project}", "sleep 1400", "action run codex",
         "wait-chat-ready", "wait-shown chat-composer", "click chat-trigger-model",
         "wait-shown chat-model:gpt-6-luna", "click chat-model:gpt-6-luna", "sleep 1300",
         "click chat-trigger-effort", "wait-shown chat-effort-low", "click chat-effort-low",
         "sleep 1200"]
key = "Yes" + secrets.token_hex(3)
prompt = ("Use functions.request_user_input_async NOW with exactly one question 'Which color?' "
          f"with options '{key}' and 'No'. After asking, run sleep 10 using exec_command while waiting for my answer. "
          "This tests live questions during a running turn. Only after receiving the reply, respond Received plus a space and the selected option exactly.")
if args.case == "long-answer":
    question = ("Would you like the weekly summary to include every active project, the latest completed tasks, "
                "and a list of pending decisions? You can change your preferences later. The summary is for your "
                "own review and will remain local to this device. No other project members will receive a copy. "
                "Should the summary also include a separate section for archived tasks?")
    prompt = prompt.replace("Which color?", question)
if args.case == "queue-stop":
    steps += ["chat-send Run sleep 15 in the terminal and then reply Done.", "wait-shown chat-steer-ready",
              "click chat-composer", f"keys Reply only {key}", "key enter", "expect-chat-queued 1",
              "sleep 1200", "click chat-stop", "wait-chat-state idle", "wait-shown chat-queue-resume",
              "sleep 1400", "expect-chat-queued 1", "shot stopped", "click chat-queue-resume",
              f"wait-chat-reply {key}", "expect-chat-queued 0"]
    presentation = ["expect-hidden chat-queued-card"]
elif args.case == "queue-resume":
    # A question in the final reply holds the FIFO until the answer turn finishes.
    attachment = app.parents[2] / "site/assets/img/og.png"
    prompt = ("Run sleep 5 in the terminal. Then reply with exactly three plain lines. "
              "Line one: Which color? Line two: [1] Blue Line three: [2] Red "
              "Do not call a question tool. After I choose a color reply only Chosen.")
    first, second = ["Item" + secrets.token_hex(3) for _ in range(2)]
    steps += [f"chat-send {prompt}", "wait-shown chat-steer-ready"]
    for marker in (first, second):
        steps += [f"chat-attach {attachment}", "click chat-composer", f"keys Reply only {marker}", "key enter"]
    steps += ["wait-chat-state question", "wait-shown chat-q-opt-0", "expect-chat-queued 2",
              "shot question", "click chat-q-opt-0", "wait-hidden chat-question-card",
              "click chat-composer", "keys unrelated draft", "shot answering",
              f"wait-chat-reply {second}", "expect-chat-queued 0", "expect-chat-composer unrelated draft"]
    presentation = ["expect-hidden chat-queued-card"]
elif args.case in ("image", "queue-image"):
    # Only the image contains the selected project and the task title.
    attachment = app.parents[2] / "site/assets/img/og.png"
    prompt = ("Run sleep 9 in the terminal. Follow the newest instruction after waiting. If I attach a screenshot at any point use it. Otherwise say Missing. "
              "Do not read files or use other tools.")
    steer = "Change the reply. Read the attached screenshot and reply with the selected project folder name, a space and the exact commit title. No tools."
    steps += [f"chat-send {prompt}", "wait-chat-state running", "wait-shown chat-steer-ready",
              "sleep 2600", f"chat-attach {attachment}", "click chat-composer", f"keys {steer}",
              "expect-chat-attachments 1", "wait-shown chat-btn-steer"]
    if args.case == "queue-image":
        steps += ["key enter", "wait-shown chat-queue-steer-0", "expect-chat-queued 1",
                  "click chat-composer", "keys unrelated draft", "shot queue-image", "click chat-queue-steer-0",
                  "wait-hidden chat-queued-card", "expect-chat-composer unrelated draft"]
    else:
        steps += ["shot image", "click chat-btn-steer", "sleep 800", "expect-chat-composer"]
    steps += ["expect-chat-attachments 0", "expect-chat-queued 0", "wait-chat-reply storefront",
              "wait-chat-reply Fix OAuth redirect loop"]
    presentation = ["wait-shown chat-steer-caption", "wait-shown chat-image-0"]
else:
    steps += [f"chat-send {prompt}", "wait-chat-state question", "wait-shown chat-q-opt-0",
              "sleep 450", "shot pending"]
    if args.case == "answer-draft":
        steps += ["click chat-composer", "keys unrelated draft", f"chat-attach {app.parents[2] / 'site/assets/img/og.png'}",
                  "wait-shown chat-btn-steer", "shot draft"]
    if args.case == "custom":
        key = "Purple" + secrets.token_hex(3)
        steps += ["click chat-q-custom", f"keys {key}", "click chat-q-custom-submit"]
    else:
        steps += ["click chat-q-opt-0"]
    steps += ["sleep 800", "shot clicked", "wait-hidden chat-question-card"]
    if args.case == "answer-draft":
        steps += ["expect-chat-composer unrelated draft", "expect-chat-attachments 1", "expect-chat-queued 0"]
    steps += [f"wait-chat-reply Received {key}"]
    presentation = ["wait-shown chat-answer-caption"]
    if args.case == "long-answer":
        presentation.append("expect-height chat-answer-caption 48 260")
if args.case not in ("queue-resume", "queue-stop"):
    presentation += ["wait-shown chat-steer-bubble"]
env = {k:v for k,v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_SHOT_DIR=str(work),
           TERNARYCODE_DEV_KEEP_VISIBLE="1", TERNARYCODE_DEV_WAIT="38", TERNARYCODE_DEV_FAIL_FAST="1")


def run_desktop(commands, log_path):
    if args.no_shots:
        commands = [s for s in commands if not s.startswith("shot ")]
    env["TERNARYCODE_DEV_SCRIPT"] = ";; ".join(commands)
    with log_path.open("w") as out:
        result = subprocess.run([app], cwd=project, stdout=out, stderr=out, env=env, timeout=135)
    log = log_path.read_text(errors="replace")
    if result.returncode or "DEVTEST DONE" not in log or "DEVTEST FAIL" in log:
        raise RuntimeError(f"Native chat check failed. See {log_path}")


# A reply alone could also have come from an accidental second turn.
def verify_turn(data, project, profile, expected_images, expected_turns=1, interrupted=False):
    workspace = json.loads((data / "workspace.json").read_text())
    session, = [uuid.UUID(pane["chat"]["session_id"])
                for repo in workspace["projects"] if Path(repo["path"]).resolve() == project
                for pane in repo["panes"] if (pane.get("chat") or {}).get("session_id")]
    home = Path(profile.get("config_dir") or Path.home() / ".codex")
    rollout, = (home / "sessions").glob(f"*/*/*/rollout-*-{session}.jsonl")
    turns, images, user_texts = [], 0, []
    with rollout.open() as stream:
        meta = json.loads(next(stream))
        if meta["type"] != "session_meta" or Path(meta["payload"]["cwd"]).resolve() != project:
            raise RuntimeError("Unexpected Codex test project")
        for record in map(json.loads, stream):
            body = record["payload"]
            if record["type"] == "event_msg" and body["type"] in ("task_started", "task_complete", "turn_aborted"):
                turns.append(body)
            if record["type"] == "response_item" and body.get("role") == "user":
                images += sum(item["type"] == "input_image" for item in body["content"])
                user_texts.extend(item["text"] for item in body["content"] if item["type"] == "input_text")
    expected = ["task_started", "task_complete"] * expected_turns
    if interrupted:
        expected[1] = "turn_aborted"
    if [turn["type"] for turn in turns] != expected or any(
            start["turn_id"] != end["turn_id"] for start, end in zip(turns[::2], turns[1::2])):
        raise RuntimeError("Unexpected turn sequence")
    if images != expected_images:
        raise RuntimeError("Unexpected image count in the test turn")
    return user_texts


run_desktop(steps + presentation + ["shot done", "quit"], work / "log")
if args.reopen:
    run_desktop(["sleep 1700", "wait-chat-ready"] + presentation + ["sleep 700", "shot restored", "quit"],
                work / "reopen-log")
if args.case == "queue-stop":
    verify_turn(data, project, settings["profiles"][0], 0, 2, interrupted=True)
elif args.case == "queue-resume":
    sent = verify_turn(data, project, settings["profiles"][0], 2, 4)
    if [s.strip() for s in sent if first in s or second in s or "unrelated draft" in s] != [
            f"Reply only {first}", f"Reply only {second}"]:
        raise RuntimeError("Queued follow-ups were lost, duplicated, reordered or included the draft")
else:
    verify_turn(data, project, settings["profiles"][0], int(args.case in ("image", "queue-image")))
if args.case == "long-answer":
    workspace = json.loads((data / "workspace.json").read_text())
    if not any(row.get("question") == question for repo in workspace["projects"] for pane in repo["panes"]
               for row in ((pane.get("chat") or {}).get("resume") or {}).get("rows", [])):
        raise RuntimeError("Full question missing from the saved reply")
print("PASS", args.case)
