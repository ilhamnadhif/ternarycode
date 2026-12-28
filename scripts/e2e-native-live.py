"""Opt-in macOS native E2E. Uses real installed CLIs and sends billable prompts.

Build with cargo build --locked first. Use only with your own signed-in profiles.
Each case uses a private app state and a temporary git project. Keeps logs locally.
Use --case queue-steer or --case queue-row-steer with a Codex profile.
"""
import argparse
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import socket
import subprocess
import tempfile
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "target/debug/ternarycode"
DATA = Path.home() / "Library/Application Support/ternarycode"
BINS = {"codex": "codex", "claude": "claude", "antigravity": "agy"}


def verify_queue_steer(data, project, profile, marker, label):
    """Check the two turn boundaries in this test's own Codex rollout."""
    workspace = json.loads((data / "workspace.json").read_text())
    pane, = [pane for p in workspace["projects"] if Path(p["path"]).resolve() == project
             for pane in p["panes"] if pane.get("session_id") and pane.get("profile") == profile["id"]]
    session = uuid.UUID(pane["session_id"])
    home = Path(profile.get("config_dir") or Path.home() / ".codex")
    rollout, = (home / "sessions").glob(f"*/*/*/rollout-*-{session}.jsonl")
    with rollout.open() as stream:
        meta = json.loads(next(stream))
        if meta["type"] != "session_meta" or Path(meta["payload"]["cwd"]).resolve() != project:
            raise RuntimeError("Unexpected Codex test project")
        events = [row["payload"] for row in map(json.loads, stream) if row["type"] == "event_msg"]
    turns = [e for e in events if e["type"] in ("task_started", "task_complete", "turn_aborted")]
    if [e["type"] for e in turns] != ["task_started", "task_complete"] * 2:
        raise RuntimeError("Expected two consecutive completed turns")
    for start, end, expected in zip(turns[::2], turns[1::2], ["Updated" + marker, label]):
        if start["turn_id"] != end["turn_id"] or (end.get("last_agent_message") or "").strip() != expected:
            raise RuntimeError("Expected the steered answer first and the queued answer second")
    print("Verified two Codex turns in order. Steer changed the first answer and Queue started the second.")


def disconnect_driver(app, project, log, agent):
    """Interrupt only the real idle CLI started in this disposable test project."""
    deadline = time.monotonic() + 100
    while "DEVTEST LOG: disconnect-ready" not in log.read_text(errors="replace"):
        if app.poll() is not None or time.monotonic() >= deadline:
            raise RuntimeError("Test chat did not reach the disconnect step")
        time.sleep(0.1)
    program = Path(shutil.which(BINS[agent])).resolve()
    children = subprocess.check_output(["pgrep", "-P", str(app.pid)], text=True).split()
    matches = []
    for pid in children:
        command = subprocess.run(["ps", "-p", pid, "-o", "comm="], text=True, capture_output=True)
        if not command.stdout.strip() or Path(command.stdout.strip()).resolve() != program:
            continue
        cwd = subprocess.run(["lsof", "-a", "-p", pid, "-d", "cwd", "-Fn"], text=True, capture_output=True)
        if "n" + str(project) in cwd.stdout.splitlines():
            matches.append(int(pid))
    if len(matches) != 1 or app.poll() is not None:
        raise RuntimeError("Cannot uniquely identify the private test CLI")
    os.kill(matches[0], signal.SIGTERM)
    for _ in range(25):
        time.sleep(0.1)
        if app.poll() is not None:
            break
        current = subprocess.run(["pgrep", "-P", str(app.pid)], text=True, capture_output=True)
        if current.returncode in (0, 1) and str(matches[0]) not in current.stdout.split():
            print("Test CLI exited. Waiting for a new driver and a reply in the same conversation.", flush=True)
            return
    raise RuntimeError("Could not verify disconnection of the private CLI")


def settings(ids):
    # Refer to configured profile directories. Never duplicate credentials or keyrings.
    profiles = []
    presets = {}
    configured = json.loads((DATA / "settings.json").read_text())["profiles"]
    for index, name in enumerate(ids):
        src = next(p for p in configured if p["id"] == name and p.get("enabled", True))
        agent = src["agent"]
        program = shutil.which(BINS[agent])
        if not program or src.get("api_key") or src.get("extra_env"):
            raise RuntimeError(f"{name} requires an installed CLI and an existing CLI login")
        profile = dict(id=name, name=name, agent=agent, enabled=True, fallback_order=index+1,
                       use_default_auth=src.get("use_default_auth", False))
        if not profile["use_default_auth"] or src.get("config_dir"):
            directory = Path(src.get("config_dir") or DATA / "profiles" / name)
            if not directory.is_dir():
                raise RuntimeError(f"Missing profile directory for {name}")
            profile["config_dir"] = str(directory)
        profiles.append(profile)
        presets[agent] = dict(id=agent, agent=agent, name=agent, command=program)
    return dict(profiles=profiles, presets=list(presets.values()), skip_permissions=[],
                browser_agents=False, failover=dict(mode="manual", cross_provider=False))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profiles", nargs="+")
    parser.add_argument("--case", default="ask")
    parser.add_argument("--model", help="Exact model ID from the native model picker")
    parser.add_argument("--effort", help="Exact reasoning effort offered by that model")
    parser.add_argument("--interactive", action="store_true", help="Wait for the user to answer permission prompts in the app")
    args = parser.parse_args()
    if len(args.profiles) != (2 if args.case in ("switch", "failover") else 1) or len(set(args.profiles)) != len(args.profiles):
        parser.error("Use two distinct profiles for switch or failover and one profile for other cases")
    if args.case == "model" and not (args.model and args.effort):
        parser.error("model requires both --model and --effort")
    for value in [*args.profiles, args.model, args.effort]:
        if value and any(c.isspace() or c == ";" for c in value):
            parser.error("Use a single identifier per argument")
    config = settings(args.profiles)
    agent = config["profiles"][0]["agent"]
    queue_test = args.case in ("queue-steer", "queue-row-steer")
    if queue_test and agent != "codex":
        parser.error("queue-steer requires a Codex profile")
    if args.case == "failover":
        config["failover"] = dict(mode="auto", cross_provider=agent != config["profiles"][-1]["agent"])
    if args.case == "disconnect" and agent not in ("codex", "antigravity"):
        parser.error("disconnect needs a persistent CLI driver")
    work = Path(tempfile.mkdtemp(prefix="tc-native-live-")).resolve()
    print(work, flush=True)
    data, project = work / "data", work / "project"
    data.mkdir()
    project.mkdir()
    if args.case == "companion":
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            config["companion"] = dict(enabled=False, relay_enabled=False, port=sock.getsockname()[1])
    (data / "settings.json").write_text(json.dumps(config))
    marker = "Ternary" + secrets.token_hex(4)
    (project / "note.txt").write_text(marker + "\n")
    def git(*args):
        subprocess.run(["git", *args], cwd=project, check=True)
    git("init", "-q", "-b", "main")
    git("add", "note.txt")
    git("-c", "user.name=E2E", "-c", "user.email=e2e@localhost", "commit", "-qm", "Initial note")
    launch = ["sleep 1100", f"action add-project-shell {project}", "sleep 1400", f"action run {agent}",
              "wait-chat-ready", "log-chat-state", f"expect-native-chat {agent}", "wait-shown chat-composer"]
    def send(text, answer):
        return ["click chat-composer", f"keys {text}", "click chat-send", "sleep 350",
                f"wait-chat-reply {answer}", "log-chat-state"]

    read = send("Read only note.txt in this folder with a file tool and reply with its exact contents. Do not edit files.", marker)
    draft = ["click chat-composer", "keys keep my draft", "expect-chat-composer keep my draft"]
    label = "Project" + secrets.token_hex(5)
    remember = send(f"Remember the project label {label} for this chat. Respond with only the sum of 10 and 32. No tools.", "42")
    recall = send("Without tools, what is the project label I gave you earlier? Only output that label.", label)
    clear = ["click chat-composer", "key cmd+a", "key backspace", "expect-chat-composer"]
    destination = args.profiles[-1]
    target = config["profiles"][-1]["agent"]
    same = target == agent
    select_model = ["click chat-trigger-model", f"wait-shown chat-model:{args.model}",
                    f"click chat-model:{args.model}", "sleep 1300", "click chat-trigger-effort",
                    f"wait-shown chat-effort-{args.effort}", f"click chat-effort-{args.effort}", "sleep 1200",
                    f"expect-chat-settings model={args.model} effort={args.effort}"]
    check_selection = []
    if args.case in ("switch", "failover") and (args.model or args.effort):
        if not (same and args.model and args.effort):
            parser.error("Checking a switch requires the same provider and both --model and --effort")
        launch += select_model
        check_selection = select_model[-1:]
    switch = (["click chat-trigger-model", "wait-shown chat-account", "click chat-account", f"wait-shown chat-option-{destination}", f"click chat-option-{destination}"]
              if same else ["click chat-trigger-model", f"wait-shown chat-provider:{target}", f"click chat-provider:{target}"])
    if args.case == "attachments":
        shutil.copyfile(ROOT / "assets/agents/claude.png", work / "logo.png")
    if args.case == "overview":
        (work / "terminal").mkdir()
    task = ("improving the wording in note.txt. Read that file only with a file reader. Use your structured planning tool "
            "to propose three steps. Do not edit. End with PLANREADY.")
    cases = {
        "companion": draft + [
            "action toggle-companion", "sleep 850", "action open-companion-web", "wait-browser TernaryCode Companion",
            "wait-web !!document.querySelector('[data-act=focus]') => true",
            "web-click document.querySelector('[data-act=focus]')",
            "wait-web document.querySelector('#prompt-input')?.value === 'keep my draft' => true",
            "web-log (()=>{const e=document.querySelector('textarea'); e.value='Read note.txt using a file tool and explain in two sentences what the file contains. Include the exact contents. No edits.'; e.dispatchEvent(new Event('input',{bubbles:true})); document.querySelector('[data-act=send-prompt]').click(); return true;})()",
            f"wait-web document.querySelector('.answer')?.parentElement.textContent.includes('{marker}') => true",
            "wait-web !!document.querySelector('.steps') => true", "web-shot companion-chat",
            "web-click document.querySelector('[data-act=back]')", "wait-web !!document.querySelector('[data-act=focus]') => true",
            "web-shot companion-projects", "web-click document.querySelector('[data-act=focus]')",
            "wait-web !!document.querySelector('.answer') => true", "action toggle-companion",
            "expect-chat-composer", f"wait-chat-reply {marker}"],
        "overview": ["mark-pane", "click chat-composer",
                     "keys Read note.txt with a tool. In two short sentences, report the contents and explain whether the file is empty. No edits.",
                     "click chat-send", "wait-chat-state running", "click nav:overview", "wait-shown tile-chat:3",
                     "shot working", "click tile-chat:3", "wait-shown chat-composer", "expect-focused-marked",
                     f"wait-chat-reply {marker}", f"action add-project-shell {work}/terminal", "sleep 1100",
                     "keys echo OVERVIEW-OK\\r", "wait-screen OVERVIEW-OK", "click nav:overview", "action grid-all",
                     "wait-shown tile-message:3", "expect-shown tile-prompt:3", "expect-fill 5", "shot overview",
                     "click tile-tab:project:0", "wait-shown tile-pane:2", "expect-hidden tile-chat:3", "expect-fill 2",
                     "click tile-pane:2", "click tile-tab:project:1", "wait-shown tile-chat:3",
                     "click tile-chat:3", "wait-shown chat-composer", "expect-focused-marked", f"wait-chat-reply {marker}"],
        "inbox": ["mark-pane", "click chat-composer", "keys Without tools, reply only with the product of 174 and 2.",
                  "click chat-send", "action new-tab", "wait-pane-mode terminal", "click nav:inbox",
                  "expect-view inbox", "wait-queue 1", "wait-shown inbox-open", "expect-hidden inbox-approve",
                  "shot inbox", "click inbox-open", "wait-shown chat-composer", "expect-focused-marked",
                  "wait-chat-reply 348", "wait-queue 0", "click nav:inbox", "expect-view inbox",
                  "wait-hidden inbox-open", "click nav:inbox", "wait-shown chat-composer"],
        "inbox-question": ["mark-pane", "chat-set-mode plan", "click chat-composer",
                           "keys Use request_user_input to ask me to choose JSON or TOML. Use the prompt Select output format without punctuation. Wait for my choice. No file actions.",
                           "click chat-send", "wait-chat-state question", "action new-tab", "wait-pane-mode terminal",
                           "click nav:inbox", "wait-shown inbox-open", "expect-hidden inbox-approve",
                           "expect-hidden inbox-reject", "shot question", "key enter", "wait-shown chat-question-card",
                           "expect-focused-marked", "wait-queue 1"],
        "inbox-permission": ["mark-pane", "chat-set-mode untrusted", "click chat-composer",
                             "keys Run python3 -c 'print(23*17)' and return the number from its output.",
                             "click chat-send", "wait-chat-state approval", "click nav:inbox", "wait-shown inbox-approve",
                             "expect-shown inbox-reject", "shot approval", "click inbox-open", "wait-shown chat-btn-allow",
                             "expect-focused-marked", "wait-chat-state approval"],
        "failover": ["click chat-composer",
                     f"keys Without using tools, reply with only the project label {label}.",
                     "click chat-send", f"wait-chat-failover {args.profiles[0]} {destination}",
                     "log-chat-state", "shot switched", "wait-chat-ready", f"expect-native-chat {target}",
                     f"expect-chat-profile {destination}", f"wait-chat-reply {label}",
                     "expect-chat-composer", f"expect-chat-profile {destination}"],
        "proposal": ["click chat-starter-0", "expect-chat-settings mode=plan",
                     "keys changing the single line in note.txt to lowercase. Use a native plan with three pending steps. Do not use tools or change files. Wait for my approval.",
                     "click chat-send", "sleep 1000", "wait-chat-state idle|approval|question",
                     "log-chat-state", "shot proposal", "expect-shown chat-plan-card",
                     "expect-shown chat-plan-approve", "click chat-plan-edit", "keys Keep the last character unchanged",
                     "expect-chat-composer Keep the last character unchanged"],
        "continue": ["click chat-composer", "keys Write detailed descriptions of the first 25 prime numbers. No tools.",
                     "click chat-send", "wait-chat-state running", "sleep 1200", "click chat-send",
                     "wait-chat-state idle", "remember-chat-session", "shot stopped"] +
                    send("Stop the list. Only give the product of 17 and 37. No tools.", "629") + ["expect-same-chat-session"],
        "disconnect": remember + ["remember-chat-session"] + draft + ["log disconnect-ready",
                      "sleep 3000", "wait-chat-ready", "expect-chat-composer keep my draft",
                      f"expect-chat-profile {args.profiles[0]}", "expect-same-chat-session"] +
                      clear + recall + ["expect-same-chat-session"],
        "answer": ["click chat-composer",
                   "keys Ask me to choose JSON or TOML using a structured question with two choices. Wait for my selection. Only after selection reply with the chosen name and FORMATSET.",
                   "click chat-send", "sleep 700", "wait-chat-state question|idle", "shot question",
                   "expect-shown chat-question-card", "click chat-q-opt-0", "sleep 450", "wait-chat-reply FORMATSET"],
        "model": select_model +
                 send("Only output the product of 29 and 19. No tools.", "551") +
                 [f"expect-chat-settings model={args.model} effort={args.effort}"],
        "conflict": ["click chat-composer",
                     "keys Read note.txt, then replace its entire contents with UPDATEDBYAGENT. Verify the edit. No other changes.",
                     "click chat-send", "wait-chat-state running", f"open-file {project}/note.txt",
                     "wait-shown editor-text", "click editor-text", "keys LOCALDRAFT", "wait-editor LOCALDRAFT",
                     "wait-conflict", "wait-editor LOCALDRAFT", f"expect-file {project}/note.txt UPDATEDBYAGENT",
                     f"expect-not-file {project}/note.txt LOCALDRAFT"],
        "readonly": ["chat-set-mode plan", "expect-chat-settings mode=plan"] +
                    send("Read only note.txt with a file reader or cat. Tell me its exact contents and how you would improve it. No edits.", marker) +
                    ["expect-chat-settings mode=plan"],
        "resume": remember + ["remember-chat-session"] + draft + ["restart-in-place", "sleep 2600",
                  "wait-chat-ready", "expect-chat-composer keep my draft"] + clear + recall + ["expect-same-chat-session"],
        "switch": remember + ["remember-chat-session"] + draft + switch + [
            "sleep 1300", "wait-chat-ready", f"expect-native-chat {target}", f"expect-chat-profile {destination}",
            "expect-chat-composer keep my draft", "shot switched",
            *check_selection,
            *(["expect-same-chat-session"] if same else []),
        ] + clear + recall + ["expect-same-chat-session" if same else "expect-new-chat-session"],
        "branch": remember + ["remember-chat-session"] + draft + ["click chat-history", "wait-shown chat-branch",
                  "click chat-branch", "sleep 650", "wait-chat-ready", "expect-chat-composer"] + recall + ["expect-new-chat-session"],
        "attachments": [f"drop chat-composer {work}/logo.png", "expect-chat-attachments 1",
                        "wait-shown chat-attach-chip-0", "shot attachment"] +
                       send("Identify the AI assistant logo in the attached picture. Answer with its name only. Do not use tools.", "Claude"),
        "compact": remember + ["remember-chat-session", "chat-send /compact", "sleep 900",
                               "wait-chat-state idle", "log-chat-state", "shot compact", "expect-same-chat-session"] + recall,
        "report": send("Return a markdown table with two columns, item and result, for 81 times 9 and 81 times 8. Do not use tools.", "729"),
        # Only the first turn can read the random marker. The steer supplies a new
        # prefix, never the complete answer. The queued turn has a separate reply.
        "queue-steer": [
            "click chat-composer",
            "keys Read note.txt with a tool. Reply only with the prefix Original followed immediately by the file contents. No edits.",
            "click chat-send", "wait-chat-state running", "wait-shown chat-steer-ready", "remember-chat-session",
            "click chat-composer", f"keys Reply only with {label}. No tools.",
            "wait-shown chat-btn-queue", "key enter", "wait-shown chat-queued-card",
            "expect-chat-queued 1", "expect-chat-composer",
            "click chat-composer", "keys Change the prefix to Updated. Keep the file contents immediately after it with no spaces.",
            *(["key enter", "wait-shown chat-queue-steer-1", "expect-chat-queued 2",
               "click chat-queue-steer-1", "wait-shown chat-queue-steer-0"]
              if args.case == "queue-row-steer" else
              ["wait-shown chat-btn-steer", "click chat-btn-steer", "wait-shown chat-steer-ready"]),
            "expect-chat-composer", "expect-chat-queued 1", "log-chat-state",
            f"wait-chat-reply {label}", f"expect-chat-contains Updated{marker}",
            "expect-chat-queued 0", "expect-chat-composer", "expect-same-chat-session",
            f"expect-chat-profile {destination}",
        ],
        "queue": ["click chat-composer", "keys Read note.txt using a tool. Then list the first 40 odd numbers.",
                  "click chat-send", "wait-chat-state running", "click chat-composer",
                  "keys Reply now with only the product of 27 times 13. No more tools.", "wait-shown chat-btn-queue",
                  "click chat-btn-queue", "sleep 350", "log-chat-state", "shot queued",
                  *(["expect-chat-queued 1"] if agent == "antigravity" else []), "wait-chat-reply 351", "expect-chat-queued 0"],
        "clarify": ["click chat-composer", "keys Use your structured ask question tool to ask me to pick an output format. Offer JSON or TOML. Wait for my answer before continuing.",
                    "click chat-send", "sleep 600", "wait-chat-state question|idle", "log-chat-state", "shot question", "expect-shown chat-question-card"],
        "review": send("Review the current git diff for a bug. Read the code first. No edits. Name the defective function in the response.", "calculate_total"),
        "review-file": send("Read changes.diff and test_total.py using your file reader. Review this git diff. No commands or edits. Identify the defective function and the expected and actual results.", "calculate_total")
                       + ["wait-chat-reply 21", "wait-chat-reply 10"],
        "failure": send("Run python3 -m unittest test_total.py and diagnose the actual failing assertion. Reply with its exception class. No changes.", "AssertionError"),
        "permission": ["chat-set-mode untrusted", "expect-chat-settings mode=untrusted", "click chat-composer",
                       "keys Run the command python3 -c 'print(23*17)' in the project directory. Return the number from its output.",
                       "click chat-send", "sleep 700", "wait-chat-state approval|idle", "log-chat-state", "shot approval",
                       "expect-shown chat-btn-allow", "expect-shown chat-btn-deny"],

        "read": read + draft + ["restart-in-place", "sleep 2600", "wait-chat-ready",
                                "expect-chat-composer keep my draft", f"wait-chat-reply {marker}"],
        "plan": ["click chat-starter-0", "expect-chat-settings mode=plan",
                 f"keys {task}", f"expect-chat-composer Plan a fix for {task}",
                 "click chat-send", "wait-chat-reply PLANREADY"],
        "edit": send("Create only result.txt in this project containing the sum of 396 and 235 as digits. Verify it by reading the file. Reply with the sum.", "631")
                + [f"expect-file {project}/result.txt 631"],
        "commands": ["click chat-composer", "keys /", "wait-shown chat-ac-item-0", "shot slash", "key esc",
                     "wait-hidden chat-ac-item-0", "click chat-trigger-model", "wait-shown chat-provider:codex",
                     "wait-shown chat-provider:claude", "wait-shown chat-provider:antigravity", "shot models"],
        "stop": ["click chat-composer", "keys Describe each of the first 30 prime numbers. No tools.",
                 "click chat-send", "wait-chat-state running", "sleep 500", "click chat-send", "wait-chat-state idle"],

        "ask": ["click chat-composer", "keys What is 174 plus 207? Reply only with the number. Do not use tools.",
                "click chat-send", "sleep 450", "wait-chat-reply 381"],
    }
    cases["queue-row-steer"] = cases["queue-steer"]
    if args.case in ("review", "review-file", "failure"):
        code = project / "total.py"
        code.write_text("def calculate_total(price, count): return price * count\n")
        (project / "test_total.py").write_text("import unittest, total\nclass TestTotal(unittest.TestCase):\n    def test_price(self): self.assertEqual(total.calculate_total(7, 3), 21)\n")
        git("add", ".")
        git("-c", "user.name=E2E", "-c", "user.email=e2e@localhost", "commit", "-qm", "Add total calculation")
        code.write_text("def calculate_total(price, count): return price + count\n")
        if args.case == "review-file":
            (project / "changes.diff").write_bytes(subprocess.check_output(
                ["git", "diff", "--no-ext-diff", "--", "total.py"], cwd=project))
    before = subprocess.check_output(["git", "diff", "--no-ext-diff", "HEAD"], cwd=project)
    if args.case not in cases:
        parser.error(f"Unknown case. Choose from {', '.join(sorted(cases))}")
    steps = launch + [f"expect-chat-profile {args.profiles[0]}"] + cases[args.case] + check_selection + ["log-chat-state", "shot result", "quit"]
    env = {k: v for k, v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
    env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_SHOT_DIR=str(work),
               TERNARYCODE_DEV_SCRIPT=";; ".join(steps), TERNARYCODE_DEV_WAIT="15" if args.case == "commands" else "60")
    env["TERNARYCODE_DEV_FAIL_FAST"] = "1"
    if args.interactive:
        env.update(TERNARYCODE_DEV_WAIT="150", TERNARYCODE_DEV_INTERACTIVE="1")
    log = work / "app.log"
    with log.open("w") as out:
        with subprocess.Popen([str(APP)], cwd=project, env=env, stdout=out, stderr=out) as result:
            try:
                if args.case == "disconnect":
                    disconnect_driver(result, project, log, agent)
                result.wait(timeout=90 + 60 * sum(s.startswith("wait-") for s in steps))
            finally:
                if result.poll() is None:
                    result.kill()
    lines = log.read_text(errors="replace").splitlines()
    for line in lines:
        if line.startswith(("DEVTEST CHAT", "DEVTEST DONE", "DEVTEST PASS", "DEVTEST FAIL")):
            print(line.split("screen tail:")[0])
    if args.case == "failover" and "DEVTEST FAIL: source answered without hitting a limit" in lines:
        print("SKIP: source quota available. No limit was triggered.")
        raise SystemExit(77)
    if (queue_test or args.case in ("readonly", "plan", "proposal", "companion")) and subprocess.check_output(["git", "status", "--porcelain"], cwd=project):
        raise SystemExit("Read-only task changed the test project")
    if args.case in ("review", "review-file", "failure") and before != subprocess.check_output(
            ["git", "diff", "--no-ext-diff", "HEAD"], cwd=project):
        raise SystemExit("Review changed tracked files")
    if list(data.glob("*.broken*")) or result.returncode or any("DEVTEST FAIL" in s for s in lines) or not any("DEVTEST DONE" in s for s in lines):
        raise SystemExit(1)
    if queue_test:
        verify_queue_steer(data, project, config["profiles"][0], marker, label)


if __name__ == "__main__":
    main()
