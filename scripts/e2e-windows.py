"""Windows desktop E2E. Run after cargo build --locked and building tc-fake-lsp.
Opt in to billable requests with --live. Logs and screenshots stay in TEMP.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import socket
import time
from concurrent.futures import ThreadPoolExecutor
from urllib.error import HTTPError
from urllib.request import ProxyHandler, Request, build_opener

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "target/debug"
PROVIDERS = dict(codex="codex", claude="claude", antigravity="agy", gemini="gemini", opencode="opencode")


def failovers():
    providers = ("codex", "claude", "antigravity")
    for src in providers:
        for dst in providers:
            if src == dst == "antigravity":
                continue
            guards = [""]
            if src == dst:
                guards += ["-draft", "-rollback"]
            if src == dst == "codex":
                guards.append("-conflict")
            if (src, dst) == ("codex", "claude"):
                guards += ["-draft", "-no-cross"]
            if (src, dst) == ("antigravity", "codex"):
                guards.append("-draft")
            for guard in guards:
                steps = (f"action run-agent {src};; wait-chat-ready;; expect-native-chat {src};; "
                         "expect-chat-profile first;; chat-send fix checkout;; wait-chat-state running;; ")
                draft = "expect-chat-composer unsent-783"
                if guard in ("-draft", "-rollback"):
                    steps += f"click chat-composer;; keys unsent-783;; {draft};; "
                steps += "write-file \"{fixtures}/fire\" now;; wait-file {fixtures}/limited;; "
                if guard == "-rollback":
                    steps += ("wait-file {fixtures}/target-started;; sleep 1300;; wait-chat-ready;; "
                              f"expect-native-chat {src} {{sid}};; expect-chat-profile first;; "
                              f"expect-chat-contains without resending;; {draft}")
                elif guard in ("-conflict", "-no-cross"):
                    steps += "wait-chat-state idle;; sleep 1200;; expect-chat-profile first"
                else:
                    steps += ("wait-chat-failover first second;; wait-chat-ready;; "
                              f"wait-chat-reply Transfer verified;; expect-native-chat {dst};; expect-chat-profile second")
                    if guard:
                        steps += ";; " + draft
                yield f"failover-{src}-{dst}{guard}", steps


def prepare_failover(name, fixtures, repo, settings, env):
    _, src, dst, *_ = name.split("-")
    env["TC_TEST_FAILOVER"] = name
    settings.update(profiles=[], integrations=dict.fromkeys(("claude", "codex", "antigravity"), "off"),
                    failover=dict(mode="auto", cross_provider=not name.endswith("-no-cross")))
    for order, (account, agent) in enumerate([("first", src), ("second", dst)], 1):
        directory = fixtures.parent / account
        directory.mkdir()
        settings["profiles"].append(dict(id=account, agent=agent, config_dir=str(directory),
                                         api_key=f"{account}-fixture", fallback_order=order))
        if agent == "antigravity":
            settings["agy_active_account"] = account
            keyring = Path(env["TERNARYCODE_DEV_KEYRING_DIR"])
            keyring.mkdir()
            (keyring / "gemini__antigravity.bin").write_text(json.dumps(dict(fixture=account)))
    sid = "11111111-2222-3333-4444-555555555555"
    history = f"sessions/2026/12/01/rollout-{sid}.jsonl"
    if src == "claude":
        sid = "test-claude"
        history = f"projects/{re.sub('[^A-Za-z0-9]', '-', str(repo))}/{sid}.jsonl"
    original, copy = (fixtures.parent / a / history for a in ("first", "second"))
    if src == dst:
        original.parent.mkdir(parents=True)
        original.write_text(json.dumps(dict(type="session_meta", payload=dict(id=sid, cwd=str(repo)))) +
                            '\n{"type":"user","message":{"content":"prior-turn"}}\n')
        if name.endswith("-conflict"):
            copy.parent.mkdir(parents=True)
            copy.write_text("divergent-history")

    def verify(data):
        started = (fixtures / "target-started").exists()
        handoffs = data / "handoffs"
        if name.endswith(("-conflict", "-no-cross")):
            return not started and not handoffs.exists() and (
                src != dst or copy.read_text() == "divergent-history")
        if src == dst:
            return started and not handoffs.exists() and copy.is_file() and original.read_bytes() == copy.read_bytes()
        path = handoffs / "pane-3.md"
        text = path.read_text(encoding="utf-8") if path.exists() else ""
        return (started and "Prior work" in text and "fix checkout" in text
                and "private-fixture-value" not in text and "unsent-783" not in text)

    return sid, verify


def check_companion(info):
    # The token is generated inside the test app. Keep all requests on loopback.
    for _ in range(100):
        if info.is_file() and info.stat().st_size:
            break
        time.sleep(.15)
    config = json.loads(info.read_text(encoding="utf-8"))
    info.unlink()
    base = f"http://127.0.0.1:{config['port']}"
    client = build_opener(ProxyHandler({}))

    def request(path, body=None, token=None, expected=200):
        headers = {"Content-Type": "application/json"}
        if token:
            headers["Authorization"] = f"Bearer {token}"
        data = json.dumps(body).encode() if body else None
        try:
            with client.open(Request(base + path, data, headers), timeout=4) as response:
                if response.status != expected:
                    raise ValueError(f"unexpected HTTP {response.status}")
                if path.startswith("/api/events"):
                    return json.loads(response.readline().decode().removeprefix("data: "))
                return json.load(response)
        except HTTPError as error:
            if error.code != expected:
                raise

    request("/api/state", expected=401)
    request("/api/pair", dict(token="XXXX-YYYY-ZZZZ", device_name="Fixture"), expected=403)
    paired = request("/api/pair", dict(token=config["token"], device_name="Windows fixture"))
    bearer = paired["device_token"]
    for state in (request("/api/state", token=bearer), request("/api/events?token=" + bearer)):
        if not any(project["name"] == "alpha" for project in state["projects"]):
            raise ValueError("missing project")
    request("/api/pane/2/input", dict(action="invalid_action"), bearer, 400)
    request("/api/pane/2/input", dict(text="Write-Output (652 * 17)", enter=True), bearer)


def scenarios():
    yield from failovers()
    yield "pairing", ("action pairing;; sleep 600;; expect-dialog open;; wait-relay off;; "
                      "action toggle-companion;; wait-shown pairing-qr;; expect-shown pairing-endpoint;; "
                      "expect-companion-url {info};; key esc;; sleep 400;; wait-screen 11084;; "
                      "action pairing;; sleep 500;; action toggle-companion;; sleep 600;; "
                      "expect-hidden pairing-qr;; wait-relay off;; key esc")
    chat = "action new-chat;; wait-chat-ready;; expect-native-chat codex;; wait-shown chat-composer;; "
    turn = chat + "click chat-composer;; keys hello;; click chat-send;; wait-chat-reply Native chat reply;; "
    draft = "click chat-composer;; keys unsent draft;; expect-chat-composer unsent draft;; "
    yield "native-chat", (turn + draft + "click chat-trigger-model;; wait-shown chat-provider:claude;; "
                          "click chat-provider:claude;; sleep 500;; wait-chat-ready;; expect-native-chat claude;; "
                          "expect-chat-composer unsent draft;; wait-shown chat-provider:antigravity;; "
                          "click chat-provider:antigravity;; sleep 500;; wait-chat-ready;; "
                          "expect-native-chat antigravity;; expect-chat-composer unsent draft")
    yield "native-chat-restore", (turn + draft + "sleep 1500;; relaunch;; sleep 2200;; wait-chat-ready;; "
                                  "expect-native-chat codex 11111111-2222-3333-4444-555555555555;; "
                                  "expect-chat-composer unsent draft;; wait-shown session-pane:2")
    yield "native-chat-branch", (turn + draft + "click chat-history;; wait-shown chat-branch;; "
                                 "click chat-branch;; sleep 500;; wait-chat-ready;; expect-chat-branch")
    yield "native-chat-inbox", (chat + "chat-send inbox-question;; wait-chat-state question;; click nav:inbox;; "
                                "wait-shown inbox-open;; expect-hidden inbox-approve;; click inbox-open;; "
                                "wait-shown chat-question-card;; click chat-q-opt-0;; wait-chat-reply Resolved 701")
    yield "native-chat-close", (chat + draft + "click tab-close:1;; expect-dialog open;; key esc;; "
                                "sleep 300;; expect-dialog closed;; expect-chat-composer unsent draft")
    yield "native-chat-worktree", (chat + "click chat-btn-plus;; wait-shown chat-pop-attach;; expect-hidden chat-worktree;; key esc;; "
                                   "right-click project:alpha;; wait-shown project-new-terminal;; click project-new-terminal;; "
                                   "wait-pane-mode terminal;; action worktree codex isolated main;; sleep 2000;; wait-chat-ready;; "
                                   "expect-native-chat codex;; expect-chat-worktree")
    # Activate only the parent test process. A background window must keep its unread badge.
    yield "native-chat-foreground", (chat + "mark-pane;; chat-set-mode untrusted;; chat-send inbox-allow;; "
                                     "wait-chat-state approval;; click nav:inbox;; wait-shown inbox-approve;; "
                                     "key enter;; wait-shown att-review:3;; wait-queue 1;; click inbox-open;; "
                                     "wait-shown chat-composer;; expect-focused-marked;; wait-chat-reply Resolved 702;; "
                                     "spawn & '{focus}';; sleep 3500;; "
                                     "expect-looked-at yes;; wait-queue 0")
    # A finished turn stays unread while another window has OS focus. Exercise the
    # explicit Seen action so an unattended run also checks that the queue empties.
    yield "native-chat-approvals", (chat + "mark-pane;; chat-send inbox-question;; wait-chat-state question;; "
                                    "click nav:inbox;; wait-shown inbox-open;; click inbox-seen;; wait-queue 0;; "
                                    "sleep 1800;; click nav:inbox;; wait-shown chat-question-card;; click chat-q-opt-0;; "
                                    "wait-chat-reply Resolved 701;; chat-set-mode untrusted;; chat-send inbox-allow;; "
                                    "wait-chat-state approval;; click nav:inbox;; wait-shown inbox-approve;; "
                                    "key enter;; wait-shown att-review:3;; click inbox-seen;; wait-queue 0;; "
                                    "click nav:inbox;; wait-shown chat-composer;; expect-focused-marked;; wait-chat-reply Resolved 702;; "
                                    "chat-send inbox-deny;; wait-chat-state approval;; click nav:inbox;; "
                                    "wait-shown inbox-reject;; click inbox-reject;; wait-shown att-review:3;; "
                                    "click inbox-all-seen;; wait-queue 0;; click nav:inbox;; wait-shown chat-composer;; "
                                    "wait-chat-reply Resolved 703")
    yield "native-chat-overview", (chat + "mark-pane;; chat-send inbox-question;; wait-chat-state question;; "
                                   "action add-project-shell {beta};; sleep 1300;; action grid;; action grid-all;; "
                                   "wait-shown tile-message:3;; expect-shown tile-chat:3;; expect-shown tile-prompt:3;; "
                                   "wait-shown tile-pane:5;; expect-fill 5;; click tile-chat:3;; "
                                   "wait-shown chat-question-card;; expect-focused-marked")
    yield "native-chat-worker", (chat + "chat-send tree fixture;; wait-chat-reply Tree ready 4;; " + draft +
                                 "wait-chat-reply Parent answered;; expect-chat-composer unsent draft;; "
                                 "wait-shown chat-agents;; expect-hidden session-pane:4;; click chat-agent:worker-4;; "
                                 "wait-shown chat-agent-close;; expect-native-chat codex;; expect-inline 4 TREE-WORKER;; "
                                 "click chat-agent-close;; wait-hidden chat-agent-close")
    yield "terminal", (r"wait-pane-mode terminal;; keys Write-Output (177 * 39)\r;; wait-screen 6903;; "
                       "wait-status idle;; action find;; sleep 350;; keys 6903;; wait-shown terminal-find:1;; "
                       "key esc;; wait-hidden terminal-find:1;; action split-right;; wait-tabs 0:2,3;; "
                       "action grid;; sleep 900;; expect-fill 2;; expect-fill 3")
    yield "hooks", ("expect-project alpha;; hook-latency claude PermissionRequest needs-input;; "
                    "hook-latency claude Stop idle|done")
    yield "projects", ("action add-project-shell {beta};; sleep 1300;; expect-project beta;; action new-tab;; "
                       "wait-tabs 0:4 1:5;; click project-filter;; sleep 300;; keys alp;; sleep 400;; "
                       "expect-shown project:alpha;; expect-hidden project:beta;; key enter;; sleep 400;; "
                       "expect-project alpha;; expect-shown project:beta;; action select 1;; sleep 400;; "
                       "click session-pane:4;; sleep 400;; expect-tab 0")
    yield "tabs", ("action new-tab;; sleep 800;; action new-tab;; wait-tabs 0:2 1:3 2:4;; sleep 800;; "
                   "mouse down tab:2;; sleep 120;; mouse drag tab:2@0.3,0.5;; sleep 120;; "
                   "mouse drag tab:1@0.5,0.5;; sleep 120;; mouse drag tab:0@0.2,0.5;; sleep 150;; "
                   "mouse up tab:0@0.2,0.5;; wait-tabs 0:4 1:2 2:3")
    yield "files", (r"action editor;; wait-tree edit.txt;; click files-button:0;; sleep 400;; keys hello.txt\r;; "
                    r"wait-open hello.txt;; wait-tree hello.txt;; action rename hello.txt;; sleep 400;; "
                    r"keys renamed\r;; wait-tree renamed.txt;; wait-open renamed.txt;; click files-button:1;; "
                    r"sleep 400;; keys docs/api\r;; wait-tree docs")
    yield "editor", ("open-file {repo}/edit.txt;; wait-editor original;; write-file \"{repo}/edit.txt\" external;; "
                     "wait-editor external;; click editor-text;; sleep 300;; keys mine;; wait-editor mine;; "
                     "write-file \"{repo}/edit.txt\" agent;; wait-conflict;; expect-not-file \"{repo}/edit.txt\" mine;; "
                     "action force-save;; sleep 500;; expect-file \"{repo}/edit.txt\" mine")
    yield "lsp", ("goto \"{repo}/src/main.rs\" 1 14;; wait-active main.rs;; expect-no-lsp;; action ide def;; "
                  "wait-active util.rs;; wait-diag 1 0;; action ide back;; wait-active main.rs;; wait-caret 2;; "
                  "action ide refs;; wait-locations 2;; key esc;; sleep 300;; action ide rename;; wait-rename;; "
                  r'sleep 300;; keys helper2\r;; sleep 1200;; expect-file "{repo}/src/util.rs" fn helper2(;; '
                  "expect-file \"{repo}/src/main.rs\" helper2(1);; action ide undo;; sleep 800;; "
                  "expect-file \"{repo}/src/util.rs\" fn helper(;; expect-file \"{repo}/src/main.rs\" helper(1)")
    yield "review", ("hook 2 claude SessionStart;; sleep 400;; wait-snapshot;; write-file \"{repo}/edit.txt\" changed;; "
                     "write-file \"{repo}/new.txt\" new;; rm-file {repo}/gone.txt;; sleep 400;; action review;; "
                     "wait-review Added:new.txt,Deleted:gone.txt,Modified:edit.txt;; action expand-panel;; "
                     "sleep 500;; expect-hidden stage;; action expand-panel;; sleep 500;; expect-shown stage;; "
                     "action history;; sleep 700;; expect-shown panel;; action zen;; sleep 500;; expect-hidden panel")
    yield "documents", ("open-file {repo}/data.csv;; wait-doc kind=csv state=ready rows=3 cols=3;; "
                        "click doc-body;; action find;; sleep 300;; keys beta;; wait-doc matches=1 cell=2,0;; "
                        "key esc;; open-file {repo}/logo.png;; wait-doc kind=image pictures=1")
    pages = "General Appearance Terminal Agents Accounts Browser Editor Notifications Phone Updates About"
    yield "settings", ("action settings;; sleep 400;; expect-dialog open;; "
                       + "".join(f"click settings:{page};; sleep 250;; " for page in pages.split())
                       + "key esc;; sleep 400;; expect-dialog closed")
    yield "automation", ("click nav:automations;; sleep 350;; click auto-empty-new;; wait-shown auto-modal;; "
                         "expect-shown auto-modal-save;; click auto-modal-cancel;; wait-hidden auto-modal;; "
                         "automation-add Windows Shell|shell|bg|project|echo WINRESULT > result.txt;; "
                         "wait-automation Windows Shell|needs-review;; expect-file \"{repo}/result.txt\" WINRESULT")


def run(work, name, steps, agent=None):
    case = work / name
    data, repo, beta = case / "data", case / "alpha", case / "beta"
    for directory in [data, repo / "src", beta]:
        directory.mkdir(parents=True)
    (repo / "edit.txt").write_text("original\n")
    (repo / "gone.txt").write_text("gone\n")
    (repo / "data.csv").write_text("name,x,y\nalpha,1,2\nbeta,3,4\n")
    (repo / "src/main.rs").write_text('fn main() {\n    let x = helper(1);\n    println!("{x}");\n}\n')
    (repo / "src/util.rs").write_text("pub fn helper(a: i32) -> i32 {\n    a + 1\n}\n\n// BUG here\n")
    shutil.copyfile(ROOT / "assets/agents/claude.png", repo / "logo.png")
    for args in [["init", "-q", "-b", "main"], ["add", "."],
                 ["-c", "user.name=E2E", "-c", "user.email=test@localhost", "commit", "-qm", "Fixture"]]:
        subprocess.run(["git", *args], cwd=repo, check=True, capture_output=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("TERNARYCODE_", "CODEX_"))}
    env.update(TERNARYCODE_DATA_DIR=str(data), TERNARYCODE_SHOT_DIR=str(case),
               TERNARYCODE_DEV_FAIL_FAST="1", TERNARYCODE_DEV_WAIT="120" if agent else "12",
               TERNARYCODE_E2E_OPENED=str(case / "links.txt"))
    settings = dict(browser_agents=bool(agent), skip_permissions=[], check_updates=False,
                    failover=dict(mode="manual", cross_provider=False))
    if agent == "gemini":
        # Trust only the disposable project for this process, without editing trustedFolders.
        env["GEMINI_CLI_TRUST_WORKSPACE"] = "true"
    if not agent:
        env.update(TERNARYCODE_DEV_KEYRING_DIR=str(case / "keyring"), TERNARYCODE_AGENT_HOME=str(case / "home"),
                   TERNARYCODE_LSP_OVERRIDE=str(BIN / "tc-fake-lsp.exe"))
    fixtures = case / "home" / ("bin" if name.startswith("failover-") else "native tools")
    if name.startswith(("native-chat", "failover-")):
        fixtures.mkdir(parents=True)
        env["TERNARYCODE_DEV_CHAT_BIN"] = str(fixtures)
        env["PYTHONUTF8"] = "1"
        settings["presets"] = []
        for slug in ("codex", "claude", "antigravity"):
            cli = PROVIDERS[slug]
            shutil.copyfile(ROOT / "scripts/e2e-native-chat.py", fixtures / cli)
            shim = fixtures / f"{cli}.cmd"
            shim.write_text(f'@echo off\n"{sys.executable}" -u "%~dp0{cli}" %*\n')
            settings["presets"].append(dict(id=slug, name=slug, agent=slug, command=f'"{shim}"'))
    focus = case / "focus.ps1"
    if name == "native-chat-foreground":
        focus.write_text(r"""
$ErrorActionPreference = "Stop"
Add-Type -Namespace Tc -Name Focus -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr handle);'
$parent = (Get-CimInstance Win32_Process -Filter "ProcessId=$PID").ParentProcessId
$app = Get-Process -Id $parent
if ($app.ProcessName -ne "ternarycode") { throw "Missing test process" }
Start-Sleep 1
(New-Object -ComObject WScript.Shell).AppActivate([int]$parent) | Out-Null
[Tc.Focus]::SetForegroundWindow($app.MainWindowHandle)
""")
    info = case / "pair.json"
    if name == "pairing":
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            settings["companion"] = dict(enabled=False, relay_enabled=False, port=sock.getsockname()[1])
    sid, verify = "", None
    if name.startswith("failover-"):
        sid, verify = prepare_failover(name, fixtures, repo, settings, env)
    (data / "settings.json").write_text(json.dumps(settings))
    steps = steps.format(focus=focus.as_posix().replace("'", "''"), info=info.as_posix(),
                         fixtures=fixtures.as_posix(), sid=sid, repo=repo.as_posix(), beta=beta.as_posix())
    steps = f"sleep 1100;; action add-project-shell {repo.as_posix()};; sleep 1600;; {steps}"
    checks = 0
    for index, phase in enumerate(steps.split(";; relaunch;; ")):
        env["TERNARYCODE_DEV_SCRIPT"] = f"{phase};; shot result-{index};; quit"
        log = case / ("app.log" if not index else "restore.log")
        if name == "pairing":
            with ThreadPoolExecutor(max_workers=1) as pool:
                peer = pool.submit(check_companion, info)
                status, detail = launch(repo, env, log, data, agent)
                if peer.exception():
                    return "FAIL", f"Companion client {type(peer.exception()).__name__}, see {log}"
        else:
            status, detail = launch(repo, env, log, data, agent)
        if status != "PASS":
            return status, detail
        checks += detail
    if verify and not verify(data):
        return "FAIL", "incorrect failover history, target or handoff"
    return "PASS", f"{checks} checks"


def launch(repo, env, log, data, agent):
    with log.open("wb") as out:
        try:
            result = subprocess.run([BIN / "ternarycode.exe"], cwd=repo, env=env, stdout=out, stderr=out,
                                    timeout=270 if agent else 75)
        except subprocess.TimeoutExpired:
            return "FAIL", "timeout"
    text = log.read_text(encoding="utf-8", errors="replace")
    done = re.search(r"^DEVTEST DONE passed=([1-9]\d*) failed=0$", text, re.M)
    if log.parent.name == "native-chat-foreground" and "DEVTEST FAIL: expect-looked-at yes (got false)" in text:
        return "BLOCKED", "No foreground focus. Activate the test window and rerun on a dedicated desktop."
    if agent == "claude" and not result.returncode and not done and "Not logged in" in text and "Please run /login" in text:
        return "BLOCKED", "Claude CLI login required"
    if result.returncode or not done or "DEVTEST FAIL" in text or list(data.glob("*.broken*")):
        return "FAIL", f"exit={result.returncode}, see {log}"
    return "PASS", int(done[1])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", action="store_true", help="Only live providers, one prompt each")
    parser.add_argument("--only", default="", help="Substring of the scenario name")
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("Windows desktop required")
    for exe in ("ternarycode.exe", "ternarycode-hook.exe"):
        if not (BIN / exe).is_file():
            parser.error(f"Missing {exe}. Run cargo build --locked first.")
    work = Path(tempfile.mkdtemp(prefix="tc-win-"))
    print(work, flush=True)
    results = {}
    cases = list(scenarios())
    if args.live:
        prompt = "What is 174 plus 207? Reply only with the number. Do not use tools."
        cases = [(f"live-{agent}", f"action run-agent {agent};; wait-chat-ready;; expect-native-chat {agent};; "
                  f"wait-shown chat-composer;; click chat-composer;; keys {prompt};; "
                  "click chat-send;; wait-chat-reply 381;; log-chat-state")
                 for agent in ("codex", "claude", "antigravity")]
        # Terminal-only CLIs. Match a computed answer absent from the typed command.
        for agent, option in (("gemini", "-p"), ("opencode", "run")):
            exe = Path(shutil.which(agent) or agent).name
            cases.append((f"live-{agent}", f"wait-pane-mode terminal;; keys {exe} {option} "
                          f"'{prompt}' | Set-Content -Encoding ascii reply.txt; echo TC-$LASTEXITCODE\\r;; "
                          "wait-screen TC-0;; expect-file \"{repo}/reply.txt\" 381"))
    for name, steps in cases:
        if args.only not in name:
            continue
        agent = name.removeprefix("live-") if args.live else None
        if agent and not shutil.which(PROVIDERS[agent]):
            status, detail = "BLOCKED", "CLI unavailable"
        elif name == "lsp" and not (BIN / "tc-fake-lsp.exe").is_file():
            status, detail = "BLOCKED", "Build tc-fake-lsp first"
        else:
            status, detail = run(work, name, steps, agent)
        results[name] = status
        print(status, name, detail, flush=True)
        (work / "results.json").write_text(json.dumps(results, indent=2))
    if not results:
        parser.error("No matching scenarios")
    return int(any(value != "PASS" for value in results.values()))


if __name__ == "__main__":
    sys.exit(main())
