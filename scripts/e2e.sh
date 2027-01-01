#!/usr/bin/env bash
# End-to-end checks of the real app (debug build, macOS): each scenario runs TernaryCode with a
# private data folder and a `TERNARYCODE_DEV_SCRIPT`, injecting real keyboard and mouse events.
# Projects are temporary folders; nothing outside them is touched. A window appears while it runs.
#
#   scripts/e2e.sh            # all scenarios
#   scripts/e2e.sh editor     # only scenarios whose name contains "editor"
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
cargo build >/dev/null 2>&1 || { echo "build failed"; exit 1; }
# A language server answering from plain text: every scenario uses it (none starts a real one).
cargo build -p tc-lsp --bin tc-fake-lsp >/dev/null 2>&1 || { echo "fake language server build failed"; exit 1; }
FAKE_LSP="$ROOT/target/debug/tc-fake-lsp"
LSP="$FAKE_LSP"
WORK=$(mktemp -d "${TMPDIR:-/tmp}/tc-e2e.XXXXXX")
# The accounts' keyring is a folder here, never the system's (a scenario that signs in or switches
# an Antigravity account would otherwise change the developer's own login).
export TERNARYCODE_DEV_KEYRING_DIR="$WORK/keyring"
BIN="$ROOT/target/debug/ternarycode"
ONLY="${1:-}"
PASS=0; FAIL=0

selected() {
    local names="$1"
    case "$1" in
        team) names+=" team-restart";;
        browser-1) names+=" browser-2";;
        browser-profiles) names+=" browser-profiles-2";;
        lazy-1) names+=" lazy-2";;
        quit-restore-1) names+=" quit-restore-2";;
        automations-full) names+=" automations-persist";;
    esac
    [[ -z "$ONLY" || "$names" == *"$ONLY"* ]]
}

run() { # name, seconds, script
    local name="$1" secs="$2" script="$3"
    selected "$name" || return 0
    # These fixtures exercise a project with an initial shell.
    script="${script//action add-project /action add-project-shell }"
    local data="$WORK/data-$name"
    mkdir -p "$data"
    TERNARYCODE_DATA_DIR="$data" TERNARYCODE_SHOT_DIR="$WORK" TERNARYCODE_DEV_SCRIPT="$script" TERNARYCODE_DOWNLOAD_DIR="$WORK/downloads" \
        env ${LSP:+TERNARYCODE_LSP_OVERRIDE="$LSP"} \
        perl -e 'alarm shift; exec @ARGV' "$secs" "$BIN" > "$WORK/$name.log" 2>&1
    local status=$? p f done
    p=$(grep -c "^DEVTEST PASS:" "$WORK/$name.log")
    f=$(grep -c "^DEVTEST FAIL:" "$WORK/$name.log")
    done=$(grep -Ec "^DEVTEST DONE passed=[0-9]+ failed=0$" "$WORK/$name.log")
    PASS=$((PASS + p)); FAIL=$((FAIL + f))
    if [ "$status" -eq 0 ] && [ "$f" -eq 0 ] && { [ "$done" -gt 0 ] || { [ "${4:-}" = no-done ] && [ "$p" -gt 0 ]; }; }; then
        echo "ok    $name ($p checks)"
    else
        echo "FAIL  $name ($p passed, $f failed, exit=$status, done=$done)"; grep "DEVTEST FAIL" "$WORK/$name.log" | sed 's/^/        /'
        [ "$f" -eq 0 ] && FAIL=$((FAIL + 1))
    fi
}

# Fixtures: two plain folders and a git repository.
P1="$WORK/alpha"; P2="$WORK/beta"; R="$WORK/repo"
mkdir -p "$P1/src" "$P2" "$R"
printf 'fn main() {\n    println!("v1");\n}\n' > "$P1/src/main.rs"; printf 'notes v1\n' > "$P1/notes.txt"
(cd "$R" && git init -q -b main && printf 'keep\n' > keep.txt && printf 'line 1\nline 2\nline 3\n' > edit.txt \
    && printf 'bye\n' > gone.txt && git add -A && git -c user.name=t -c user.email=t@t commit -qm init)
# The agents' own folders (their earlier sessions) live here, not in the user's home: one Claude
# Code session of alpha.
export TERNARYCODE_AGENT_HOME="$WORK/agent-home"
CLAUDE_SESSIONS="$TERNARYCODE_AGENT_HOME/.claude/projects/$(cd "$P1" && pwd -P | sed 's/[^A-Za-z0-9]/-/g')"
mkdir -p "$CLAUDE_SESSIONS"
printf '%s\n' '{"type":"user","message":{"content":"fix the checkout"},"gitBranch":"main"}' '{"type":"ai-title","aiTitle":"Checkout bug"}' \
    > "$CLAUDE_SESSIONS/11111111-1111-1111-1111-111111111111.jsonl"
# A program the panes take for Claude Code by its name (it only sleeps), with no hooks.
mkdir -p "$WORK/bin"; ln -s /bin/sleep "$WORK/bin/claude"
# Links the app opens are written here instead of opening a browser.
OPENED="$WORK/opened.txt"; export TERNARYCODE_E2E_OPENED="$OPENED"; : > "$OPENED"
# A local server that says where it listens, as dev servers do, then listens there.
printf '#!/bin/sh\nprintf "  Local:   http://localhost:%%s/\\n" "$1"\nexec nc -lk "$1"\n' > "$WORK/bin/serve"; chmod +x "$WORK/bin/serve"
# A file to drop on a terminal (a screenshot, with a space in its name).
printf 'png' > "$WORK/drop me.png"

# Native panes use isolated JSON protocol processes and never invoke installed agents.
if [ -z "$ONLY" ] || [[ "native-chat native-chat-switch native-chat-compact-card native-chat-child-approval native-chat-queue native-chat-dictation native-chat-find native-chat-manual native-chat-agents native-chat-images native-chat-restart native-chat-old-images native-chat-pick native-chat-timeline native-chat-panels native-chat-worktree native-chat-import native-chat-restore native-chat-branch native-chat-limit native-chat-limit-compact native-chat-limit-late native-chat-limit-missing native-chat-tree native-chat-agy native-chat-legacy native-chat-ui native-chat-workflow native-chat-nesting native-chat-parent-stop native-chat-slots native-chat-readonly native-chat-unicode native-chat-question-history native-chat-close companion-web-chat companion-web-links companion-web-rich companion-web-agents companion-web-usage quit-restore-2" == *"$ONLY"* ]]; then
    export TERNARYCODE_DEV_CHAT_BIN="$WORK/native"
    mkdir -p "$WORK/native"
    for cli in codex claude agy opencode; do
        cp scripts/e2e-native-chat.py "$WORK/native/$cli"
        chmod +x "$WORK/native/$cli"
    done
    for scenario in native-chat native-chat-switch native-chat-compact-card native-chat-child-approval native-chat-queue native-chat-dictation native-chat-find native-chat-manual native-chat-agents native-chat-images native-chat-restart native-chat-old-images native-chat-pick native-chat-timeline native-chat-panels native-chat-worktree native-chat-import native-chat-restore native-chat-branch native-chat-tree native-chat-agy native-chat-legacy native-chat-ui native-chat-workflow native-chat-nesting native-chat-parent-stop native-chat-slots native-chat-readonly native-chat-unicode native-chat-question-history native-chat-close companion-web-chat companion-web-links companion-web-rich companion-web-agents companion-web-usage quit-restore-2; do
        mkdir -p "$WORK/data-$scenario"
        window=''
        if [ "$scenario" = native-chat-child-approval ]; then window='"window":[40,60,1180,760],'; fi
        if [ "$scenario" = native-chat-compact-card ]; then window='"window":[40,60,960,640],'; fi
        cat > "$WORK/data-$scenario/settings.json" <<JSON
{${window}"presets":[
 {"id":"codex","name":"Codex","agent":"codex","command":"$WORK/native/codex"},
 {"id":"claude","name":"Claude","agent":"claude","command":"$WORK/native/claude"},
 {"id":"opencode","name":"OpenCode","agent":"opencode","command":"$WORK/native/opencode"},
 {"id":"antigravity","name":"Antigravity","agent":"antigravity","command":"$WORK/native/agy"}]}
JSON
    done
    start="sleep 1000;; action add-project $P1;; sleep 1300"
    launch="$start;; action new-chat;; wait-chat-ready;; expect-native-chat codex;; wait-shown chat-composer;; expect-dialog closed"
    turn="$launch;; click chat-composer;; keys hello;; click chat-send;; sleep 750;; wait-chat-state idle;; expect-chat-contains Native chat reply"
    draft="click chat-composer;; keys unsent draft;; sleep 300;; expect-chat-composer unsent draft"
    busy="$launch;; chat-send wait-for-branch-stop;; wait-shown chat-steer-ready"
    queued="chat-attach $ROOT/site/assets/img/og.png;; wait-shown chat-btn-steer;; click chat-composer;; keys queue file;; expect-chat-attachments 1;; key enter;; wait-shown chat-queued-card;; expect-chat-queued 1;; expect-chat-attachments 0"
    queued="$queued;; click chat-composer;; keys queue final;; key enter;; sleep 250;; expect-chat-queued 2;; keys remove this;; click chat-btn-queue;; wait-shown chat-queue-remove-2;; click chat-queue-remove-2;; sleep 250;; expect-chat-queued 2"
    steer="click chat-composer;; keys reject update;; key cmd+enter;; sleep 450;; expect-chat-composer reject update;; key cmd+a;; keys live update;; key cmd+enter;; sleep 450;; expect-chat-contains Applied live update;; expect-chat-queued 2"
    steer="$steer;; click chat-composer;; keys button update;; shot native-queue;; click chat-btn-steer;; sleep 400;; expect-chat-contains Applied button update;; expect-chat-queued 2"
    row_steer="expect-shown chat-queue-steer-0;; wait-shown chat-queue-steer-1;; chat-send reject update;; wait-shown chat-queue-steer-2;; $draft;; click chat-queue-steer-2;; sleep 450;; expect-chat-contains The message is still in the queue.;; expect-chat-queued 3;; expect-chat-composer unsent draft"
    row_steer="$row_steer;; click chat-queue-edit-2;; wait-shown chat-queue-save-2;; key cmd+a;; keys queued update;; key enter;; wait-shown chat-queue-steer-2;; chat-attach $ROOT/site/assets/img/og.png;; wait-shown chat-btn-steer;; shot native-row-steer;; click chat-queue-steer-2;; sleep 450;; expect-chat-contains Applied queued update;; expect-chat-queued 2;; expect-chat-composer unsent draft;; expect-chat-attachments 1;; wait-shown chat-attach-remove-0;; click chat-attach-remove-0;; sleep 250;; expect-chat-attachments 0"
    edit="wait-shown chat-queue-image-0-0;; click chat-queue-image-0-0;; wait-shown chat-lightbox-close;; click chat-lightbox-close;; wait-hidden chat-lightbox-close;; click chat-queue-edit-0;; wait-shown chat-queue-save-0;; expect-chat-composer queue file;; expect-chat-attachments 1;; click chat-attach-remove-0;; sleep 200;; expect-chat-attachments 0;; click chat-queue-cancel-0;; wait-shown chat-queue-image-0-0;; expect-chat-composer unsent draft"
    edit="$edit;; click chat-queue-edit-0;; wait-shown chat-queue-save-0;; click chat-attach-remove-0;; sleep 200;; chat-attach $ROOT/site/assets/img/icon-180.png;; wait-shown chat-attach-chip-0;; click chat-composer;; key cmd+a;; keys queue file edited;; shot native-queue-edit;; key enter;; wait-shown chat-queue-edit-0;; expect-chat-attachments 0;; expect-chat-composer unsent draft;; click chat-queue-fold;; wait-hidden chat-queue-edit-0;; click chat-queue-fold;; wait-shown chat-queue-edit-0"
    resume="click chat-stop;; wait-chat-state idle;; wait-shown chat-queue-resume;; expect-shown chat-queue-steer-disabled-1;; expect-chat-queued 2;; shot native-queue-paused;; click chat-queue-resume;; wait-chat-reply Queue order verified;; expect-chat-queued 0;; expect-chat-composer unsent draft"
    early="click chat-composer;; key cmd+a;; key backspace;; chat-send delayed start fixture;; wait-shown chat-stop;; expect-shown chat-steer-disabled;; click chat-stop;; wait-chat-state idle;; expect-chat-composer"
    rejected="chat-send reject turn fixture;; wait-chat-state running;; chat-send after rejection;; wait-chat-state idle;; wait-shown chat-queue-resume;; expect-chat-queued 1;; click chat-queue-resume;; wait-chat-reply Native chat reply;; expect-chat-queued 0"
    blocked="chat-set-mode untrusted;; chat-send card-deny;; wait-chat-state approval;; expect-shown chat-steer-disabled;; click chat-composer;; keys first;; key shift+enter;; keys line;; expect-chat-composer first\nline;; key enter;; wait-shown chat-queue-edit-0;; click chat-queue-edit-0;; wait-shown chat-queue-cancel-0;; key 1;; key esc;; wait-shown chat-queue-edit-0;; wait-chat-state approval"
    many="chat-send second;; chat-send third;; chat-send fourth;; chat-send fifth;; chat-send sixth;; sleep 400;; expect-chat-queued 6;; scroll chat-queued-card@0.5,0.75 -800;; sleep 500;; wait-shown chat-queue-remove-5;; click chat-queue-remove-5;; sleep 250;; expect-chat-queued 5;; click chat-btn-deny;; wait-chat-reply Native chat reply;; sleep 400;; expect-chat-queued 0"
    run native-chat-queue 80 "$busy;; $queued;; $steer;; $row_steer;; $edit;; $resume;; $early;; $rejected;; $blocked;; $many;; quit"
    change="click chat-trigger-model;; wait-shown chat-provider:claude"
    if [ "$(uname)" = Darwin ] && { [ -z "$ONLY" ] || [[ "companion-web-links" == *"$ONLY"* ]]; }; then
        # The same two links in the desktop reply and in the paired WebKit view.
        # Use the local companion itself as the destination, with a different host.
        webdata="$WORK/data-companion-web-links/settings.json"
        port=$(python3 - "$webdata" <<'PYLINK'
import json, socket, sys
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    data = json.load(open(sys.argv[1]))
    data["browser_here"] = False
    data["companion"] = dict(port=port, relay_enabled=False, enabled=False)
    with open(sys.argv[1],"w") as f:
        json.dump(data, f)
    print(port)
PYLINK
)
        reply="$launch;; action toggle-companion;; sleep 900;; chat-attach $ROOT/site/assets/img/og.png;; chat-send link-case $port;; wait-chat-reply Word Online;; wait-shown chat-link-0"
        links="click chat-link-0;; wait-panel shown;; wait-browser ?source=word&v=1#cite;; action show-browser;; wait-panel hidden;; click chat-link-1;; wait-browser ?source=mendeley;; wait-page-count 1"
        remote="action open-companion-web;; wait-browser TernaryCode Companion;; wait-web !!document.querySelector('[data-act=focus]') => true;; web-click document.querySelector('[data-act=focus]');; wait-web document.querySelectorAll('.answer .web-link').length === 2 => true;; web-click document.querySelector('.file [data-act=preview]');; wait-web document.querySelector('.sheet pre')?.innerText.includes('notes v1') => true;; web-click document.querySelector('[data-act=close-settings]');; web-click document.querySelector('.answer .web-link');; wait-browser ?source=word&v=1#cite;; wait-page-count 2"
        # The native page must yield to the image preview and return without reloading.
        preview="wait-shown chat-att-image-chip;; expect-web-placed;; web-log window.previewMarker=42;; click chat-att-image-chip;; wait-shown chat-lightbox-close;; expect-lightbox open;; expect-web-hidden;; shot chat-preview-browser"
        restore="click chat-lightbox-close;; wait-hidden chat-lightbox-card;; expect-lightbox closed;; expect-web-placed;; wait-web window.previewMarker => 42;; click chat-att-image-chip;; wait-shown chat-lightbox-card;; expect-web-hidden;; key esc;; wait-hidden chat-lightbox-card;; expect-web-placed"
        run companion-web-links 80 "$reply;; $links;; $remote;; $preview;; $restore;; action toggle-companion;; quit"
    fi
    if [ "$(uname)" = Darwin ] && { [ -z "$ONLY" ] || [[ "companion-web-rich" == *"$ONLY"* ]]; }; then
        # Read an older attachment beyond 60 items, exercise rich text at 320px, then open the original.
        python3 - "$WORK/data-companion-web-rich/settings.json" <<'PYRICH'
import json, socket, sys
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    data = json.load(open(sys.argv[1]))
    data["companion"] = dict(port=sock.getsockname()[1], relay_enabled=False, enabled=False)
    with open(sys.argv[1],"w") as f:
        json.dump(data, f)
PYRICH
        cp assets/icon_256.png "$P1/proof.png"
        cp site/assets/img/og.png "$WORK/pasted-image.png"
        reply="$launch;; action toggle-companion;; sleep 900;; chat-attach $WORK/pasted-image.png;; chat-send rich-case;; wait-chat-reply Release checks"
        remote="action open-companion-web;; wait-browser TernaryCode Companion;; wait-web !!document.querySelector('[data-act=focus]') => true;; web-click document.querySelector('[data-act=focus]')"
        rich="web-log document.getElementById('phone').style.width='320px';; wait-web document.querySelectorAll('.message .task').length === 2 && document.querySelector('.message ol li')?.textContent === 'Inspect the diff' => true;; wait-web !!document.querySelector('blockquote strong') && document.querySelectorAll('.rich-block .copy').length === 2 && !document.querySelector('.message img') => true;; wait-web document.querySelector('main').scrollWidth <= document.querySelector('main').clientWidth => true;; wait-web !!document.getElementById('earlier') => true"
        scroll="web-log document.querySelector('main').scrollTop=0;; wait-web !document.getElementById('earlier') && document.querySelectorAll('.tool').length === 65 => true;; wait-web document.querySelector('main').scrollTop > 0 => true;; web-shot chat-rich;; web-log (document.querySelector('.rich-block pre').scrollIntoView({block:'center'}),true);; wait-web document.querySelector('.rich-block pre').scrollWidth > document.querySelector('.rich-block pre').clientWidth => true;; web-shot chat-table;; web-log document.querySelector('main').scrollTop=0"
        images="wait-web document.querySelector('.bubble .photo img')?.naturalWidth === 480 => true;; web-shot companion-images;; web-click document.querySelector('.bubble .photo');; wait-web document.querySelector('.sheet img.report')?.naturalWidth === 1200 => true;; web-shot companion-preview;; web-click document.querySelector('[data-act=close-settings]');; web-click document.getElementById('latest');; wait-web document.querySelector('.outputs .photo img')?.naturalWidth === 256 => true;; web-shot chat-code"
        notes="web-log (document.querySelector('.file').scrollIntoView({block:'center'}),true);; sleep 180;; web-click document.querySelector('.file [data-act=preview]');; wait-web document.querySelector('.sheet pre')?.innerText.includes('notes v1') => true;; web-click document.querySelector('[data-act=close-settings]')"
        # The only file link is beyond the live message limit. Intercept the
        # download anchor so this test never writes to the real Downloads folder.
        python3 -c 'import sys;open(sys.argv[1],"wb").write(b"abc,123\n"*50000)' "$P1/export.csv"
        long_reply="chat-send long-export-case;; wait-chat-reply Export ready;; wait-web !!document.querySelector('[data-act=expand-reply]') && !!document.querySelector('[aria-label=\"Download export.csv\"]') => true;; web-click document.querySelector('[data-act=expand-reply]');; wait-web document.querySelector('main').innerText.includes('Export ready') => true"
        capture="web-log (document.addEventListener('click',function(e){const a=e.target.closest('a[download]'); if(a){e.preventDefault();window.savedName=a.download;fetch(a.href).then(r=>r.blob()).then(b=>window.savedSize=b.size)}},true),true)"
        download="web-click document.querySelector('[aria-label=\"Download export.csv\"]');; wait-web window.savedName==='export.csv' && window.savedSize===400000 => true"
        replies="wait-web document.querySelector('.answer p')?.textContent === 'Checking the build' && document.querySelectorAll('.answer').length === 2 => true;; wait-web [...document.querySelectorAll('.answer .message p,.answer .message h3')].every(el=>getComputedStyle(el).textAlign!=='right') => true"
        run companion-web-rich 105 "$reply;; $remote;; $rich;; $scroll;; $replies;; $images;; $notes;; $long_reply;; $capture;; $download;; action toggle-companion;; quit"
        rm -f "$P1/export.csv"
    fi
    if [ "$(uname)" = Darwin ] && { [ -z "$ONLY" ] || [[ "companion-web-usage" == *"$ONLY"* ]]; }; then
        # Start the chat in beta after opening idle alpha. Compare usage in both account pickers.
        uhome="$WORK/companion-accounts"
        python3 - "$WORK/data-companion-web-usage/settings.json" "$uhome" <<'PYUSAGE'
import json, pathlib, socket, sys, time
data = json.load(open(sys.argv[1]))
data["profiles"] = []
now = int(time.time())
samples = [[(300, 0), (10080, 21)], [(43200, 96)], [(300, 20), (10080, 46)]]
for idx, windows in enumerate(samples + [[]] * 8):
    home = pathlib.Path(sys.argv[2]) / f"chatgpt{idx+1}"
    folder = home / "sessions/2026/12/01"
    folder.mkdir(parents=True)
    (home / "auth.json").write_text(json.dumps(dict(access_token="fixture")))
    limits = dict(plan_type="free" if len(windows)==1 else "team")
    for key, (minutes, used) in zip(["primary", "secondary"], windows):
        limits[key] = dict(used_percent=used, window_minutes=minutes, resets_at=now+minutes*60)
    (folder / "rollout.jsonl").write_text(json.dumps(dict(payload=dict(rate_limits=limits))))
    data["profiles"].append(dict(id=home.name, name=f"ChatGPT / Codex {idx+1}", account_hint=f"long-example-address-{idx+1}@example.test", agent="codex",config_dir=str(home),fallback_order=idx+1))
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    data["companion"] = dict(port=sock.getsockname()[1],relay_enabled=False,enabled=False)
with open(sys.argv[1],"w") as f:
    json.dump(data,f)
PYUSAGE
        desktop="$start;; action add-project $P2;; sleep 1300;; action new-chat;; wait-chat-ready;; expect-chat-profile chatgpt1;; wait-shown usage-peak:chatgpt1:21;; wait-shown chat-trigger-model;; sleep 750;; click chat-trigger-model;; wait-shown chat-account;; sleep 400;; click chat-account;; wait-shown chat-option-chatgpt3;; sleep 350;; shot usage-desktop-picker;; key esc"
        connect="action toggle-companion;; sleep 900;; action open-companion-web;; wait-browser TernaryCode Companion;; wait-web document.querySelector('.project-group .repohead b')?.textContent === 'beta' => true;; wait-web document.querySelector('[data-group=idle] .repohead b')?.textContent === 'alpha' => true;; wait-web document.querySelectorAll('.repohead .folder rect[fill=currentColor]').length === 2 => true;; web-shot usage-projects;; web-log document.documentElement.dataset.theme='light';; wait-web new Set([...document.querySelectorAll('.repohead .folder')].map(el=>getComputedStyle(el).color)).size === 1 => true;; web-shot usage-projects-light;; web-log document.documentElement.dataset.theme='dark'"
        groups="web-click document.querySelector('[data-act=group][data-id=idle]');; wait-web !document.querySelector('[data-group=idle] .repo') => true;; web-click document.querySelector('[data-act=group][data-id=idle]');; wait-web !!document.querySelector('[data-group=idle] .repo') => true"
        # The phone keyboard shortens the viewport. Scroll providers without
        # moving the account control off-screen.
        visible_account="wait-web document.querySelector('.rail-left').scrollHeight <= document.querySelector('.rail-left').clientHeight + 1 && document.querySelector('.login').getBoundingClientRect().bottom <= document.querySelector('.picker').getBoundingClientRect().bottom+1 => true"
        short_picker="$visible_account;; web-shot model-picker;; web-log document.getElementById('phone').style.height='338px';; wait-web document.querySelector('.provider-list').scrollHeight>document.querySelector('.provider-list').clientHeight => true;; web-log document.querySelector('.provider-list').scrollTop=500;; $visible_account;; web-log document.getElementById('phone').style.height=''"
        picker="web-click document.querySelector('[data-group=active] [data-act=focus]');; wait-web !!document.querySelector('[data-act=engine]') => true;; web-click document.querySelector('[data-act=engine]');; wait-web !!document.querySelector('[data-act=profiles]') => true;; $short_picker;; web-click document.querySelector('[data-act=profiles]');; wait-web document.querySelectorAll('.usage-option').length === 11 => true"
        meters="wait-web document.querySelector('.usage-option.on .usage-windows')?.textContent === '5h0%Wk21%' => true;; wait-web document.querySelector('.usage-option[data-id=chatgpt2] .usage-windows')?.textContent === '30d96%' => true;; wait-web usedPercent(99.99) === 99 && usedPercent(100) === 100 && usageSummary({}) === '' => true;; sleep 350;; web-shot usage-phone-picker;; web-click document.querySelector('[data-act=close-settings]');; wait-web !!document.getElementById('modelset') => true;; web-click document.querySelector('[data-act=close-settings]');; web-click document.querySelector('[data-act=more]');; wait-web !!document.querySelector('[data-act=open-accounts]') => true;; web-click document.querySelector('[data-act=open-accounts]');; wait-web document.querySelectorAll('.usage-option').length === 11 => true"
        narrow="web-log document.getElementById('phone').style.width='320px';; wait-web [...document.querySelectorAll('.usage-option')].every(el=>el.clientWidth>=240 && el.scrollWidth<=el.clientWidth) => true;; wait-web document.querySelector('.usage-option[data-id=chatgpt11] .usage-windows').textContent === '—' => true;; web-shot usage-narrow;; web-click document.querySelector('.usage-option[data-id=chatgpt2]');; wait-web document.querySelector('[data-act=profiles]')?.innerText.includes('30d 96%') => true"
        TERNARYCODE_AGENT_HOME="$uhome" run companion-web-usage 75 "$desktop;; $connect;; $groups;; $picker;; $meters;; $narrow;; action toggle-companion;; quit"
    fi
    if [ "$(uname)" = Darwin ] && { [ -z "$ONLY" ] || [[ "companion-web-chat" == *"$ONLY"* ]]; }; then
        # The installed WebKit view connects to an isolated desktop, including
        # the real HTTP and SSE routes. Provider RPC uses the native test driver.
        webdata="$WORK/data-companion-web-chat/settings.json"
        python3 - "$webdata" <<'PYWEB'
import json, socket, sys
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    data = json.load(open(sys.argv[1]))
    data["companion"] = dict(port=sock.getsockname()[1], relay_enabled=False, enabled=False)
    with open(sys.argv[1],"w") as f:
        json.dump(data, f)
PYWEB
        connect="${launch/$P1/$R};; chat-send card-question;; wait-chat-state question;; action toggle-companion;; sleep 900;; action open-companion-web;; wait-browser TernaryCode Companion"
        answer="wait-web !!document.querySelector('[data-act=focus]') => true;; web-click document.querySelector('[data-act=focus]');; wait-web document.querySelector('#question')?.innerText.includes('Format') => true;; web-shot web-question;; web-click document.querySelector('[data-act=answer]');; wait-web document.querySelector('.answer')?.innerText.includes('Resolved 701') => true"
        remote="wait-shown chat-composer;; click chat-composer;; keys desktop draft;; wait-web document.getElementById('prompt-input')?.value === 'desktop draft' => true;; web-shot web-composer;; web-log (()=>{const e=document.querySelector('textarea'); e.value='card-allow'; e.dispatchEvent(new Event('input',{bubbles:true})); document.querySelector('[data-act=send-prompt]').click(); return true;})()"
        approval="wait-web !!document.querySelector('#question [data-act=answer]') => true;; web-click document.querySelector('[data-act=answer]');; wait-web document.getElementById('term-body').innerText.includes('Resolved 702') => true"
        retain="web-log (()=>{const e=document.querySelector('textarea'); e.value='unsent remote draft'; e.dispatchEvent(new Event('input',{bubbles:true})); return true;})();; sleep 800;; expect-chat-composer unsent remote draft;; web-click document.querySelector('[data-act=back]');; wait-web !document.querySelector('[data-tab=overview]') => true;; wait-web !!document.querySelector('[data-act=focus]') => true;; web-click document.querySelector('[data-act=focus]');; wait-web document.querySelector('textarea')?.value === 'unsent remote draft' => true"
        # A live render must not detach an active field or reset the phone's IME.
        watch_field="web-log (window.watchField=id=>{const e=window.watched=document.getElementById(id); window.lostFocus=false; e.focus(); e.onblur=()=>window.lostFocus=true; return true},true)"
        search_ime="$watch_field;; web-log watchField('search');; web-log (()=>{const e=window.watched; e.dispatchEvent(new Event('compositionstart',{bubbles:true})); e.value='测试'; e.dispatchEvent(new Event('input',{bubbles:true})); render(); e.dispatchEvent(new Event('compositionend',{bubbles:true})); return true})()"
        search_ime="$search_ime;; wait-web !window.lostFocus && document.activeElement===window.watched && window.watched.value==='测试' && document.getElementById('modelset').innerText.includes('No matching models') => true"
        cancel="chat-send card-question;; wait-web !!document.querySelector('[data-act=cancel-answer]') => true;; web-click document.querySelector('[data-act=cancel-answer]');; wait-chat-state idle;; wait-web document.querySelector('#prompt-input')?.value === '' => true;; web-click document.querySelector('[data-act=engine]');; wait-web document.querySelectorAll('[data-act=engine-type]').length === 5 => true;; sleep 350;; web-shot web-engine;; $search_ime;; web-click document.querySelector('[data-act=engine-type][data-id=copilot]');; wait-web document.querySelector('#modelset')?.innerText.includes('Use CLI login') => true;; web-click document.querySelector('[data-act=close-settings]');; wait-web paneAgentKey(currentPane()) === 'codex' => true"
        repository="web-click document.querySelector('[data-act=more]');; web-click document.querySelector('[data-act=repo]');; wait-web document.querySelectorAll('[data-act=repo-view]').length === 5 => true;; web-click document.querySelector('[data-act=repo-view][data-id=commits]');; wait-web !!document.querySelector('.repo-entry') => true;; web-click document.querySelector('[data-act=close-settings]')"
        # Exercise an actual SSE disconnect and concurrent edits from two authenticated requests.
        offline="web-log (()=>{closeStreams();connected=false;const e=document.querySelector('textarea');e.value='offline edit';e.dispatchEvent(new Event('input',{bubbles:true}));return true;})() ;; sleep 350;; expect-chat-composer unsent remote draft;; web-log startLive();; sleep 1000;; expect-chat-composer offline edit"
        conflict="web-log (()=>{closeStreams();connected=false;const e=document.querySelector('textarea');e.value='phone edit';e.dispatchEvent(new Event('input',{bubbles:true}));return true;})() ;; sleep 300;; click chat-composer;; keys more;; sleep 650;; web-log startLive();; wait-web !!document.querySelector('[data-act=conflict]') => true;; web-click document.querySelector('[data-act=conflict]');; sleep 350;; wait-web document.querySelector('.sheet').innerText.includes('phone edit') && document.querySelector('.sheet').innerText.includes('more') => true;; web-click document.querySelector('[data-act=keep-local]');; sleep 800;; expect-chat-composer phone edit"
        branches="web-click document.querySelector('[data-act=more]');; wait-web !!document.querySelector('[data-act=branch]') && !document.querySelector('[data-act=worktree], [data-act=delegate]') => true;; web-click document.querySelector('[data-act=close-settings]')"
        worktree="wait-web !!document.querySelector('[data-act=worktree]') => true;; web-click document.querySelector('[data-act=worktree]');; wait-web !!document.getElementById('branch-name') => true;; web-log document.getElementById('branch-name').value='phone-test';; web-click document.querySelector('[data-act=create-worktree]');; wait-project phone-test;; wait-chat-ready;; expect-native-chat codex;; expect-chat-worktree;; action select-name repo;; wait-web document.querySelector('.workhead')?.innerText.includes('phone-test') => true"
        # Remote edits must leave the independently synced main draft intact.
        fill_web="web-log window.fillWeb=(function(id,value){const el=document.getElementById(id); el.value=value; el.dispatchEvent(new Event('input',{bubbles:true})); return true;})"
        # Check both layout and tap order at icon-only and labelled phone widths.
        bar="wait-web (()=>{const bar=document.getElementById('control'),stop=bar.lastElementChild,queue=stop.previousElementSibling,steer=queue.previousElementSibling;return stop.dataset.act==='interrupt' && !stop.disabled && queue.matches('.enqueue') && steer.matches('.steer') && steer.getBoundingClientRect().right<=queue.getBoundingClientRect().left && queue.getBoundingClientRect().right<stop.getBoundingClientRect().left && stop.offsetWidth>=40 && bar.scrollWidth<=bar.clientWidth})() => true"
        # Use the real composer and stylesheet. Simulate a tablet with a trackpad
        # by also activating the touch media rule in the desktop WebKit view.
        wide="web-log document.body.style.width='1440px';; wait-web document.getElementById('phone').offsetWidth===960 && document.getElementById('phone').offsetLeft===240 => true;; $bar"
        tablet="web-log (()=>{const rule=[...document.styleSheets[0].cssRules].find(r=>r.media?.mediaText.includes('any-pointer')); const query=rule.media.mediaText; window.restoreTouch=()=>{rule.media.mediaText=query; document.body.style.width=''}; rule.media.mediaText='all';return true})()"
        tablet="$tablet;; web-log document.body.style.width='1366px';; wait-web document.getElementById('phone').offsetWidth===1366 && document.querySelector('.chat').offsetWidth===1366 => true;; $bar"
        tablet="$tablet;; web-log document.body.style.width='820px';; wait-web document.getElementById('phone').offsetWidth===820 && document.getElementById('dock').scrollWidth===820 => true;; $bar;; web-log (window.restoreTouch(),true)"
        phone_bar="$wide;; $tablet;; web-log document.getElementById('phone').style.width='320px';; $bar;; web-shot web-actions-small;; web-log document.getElementById('phone').style.width='364px';; $bar;; web-shot web-actions"
        web_steer="chat-send wait-for-branch-stop;; wait-shown chat-steer-ready;; wait-web !!document.querySelector('[data-act=steer]') => true;; $fill_web;; web-log fillWeb('prompt-input','live update');; $phone_bar;; web-click document.querySelector('[data-act=steer]');; web-log document.getElementById('phone').style.width='';; wait-web document.querySelector('main').innerText.includes('Applied live update') => true"
        web_queue="web-log fillWeb('prompt-input','queue me');; web-click document.querySelector('[data-act=send-prompt]');; wait-web !!document.querySelector('[data-act=queue]') && !document.getElementById('prompt-input').value => true;; web-log fillWeb('prompt-input','independent');; sleep 650;; expect-chat-composer independent;; web-click document.querySelector('[data-act=queue]');; wait-web !!document.querySelector('[data-act=queue-read]') => true"
        # Add a multi-chunk attachment through the queue editor, inspect the
        # persisted remote file, then remove just that attachment before Steer.
        web_add="web-log watchField('edit-text');; web-log (window.watched.setSelectionRange(2,4),addFiles(currentPane(),[new File(['sample'.repeat(8000)],'review.txt')],modal.edit),true);; wait-web !!document.querySelector('[data-act=queue-local]') && window.watched===document.activeElement && !window.lostFocus && window.watched.selectionStart===2 && window.watched.selectionEnd===4 => true"
        web_add="$web_add;; web-click document.querySelector('[data-act=queue-local]');; wait-web document.querySelector('.sheet-preview pre')?.textContent.length===48000 => true;; web-click document.querySelector('[data-act=close-settings]');; wait-web document.getElementById('edit-text')?.value==='queued update' => true"
        web_edit="web-click document.querySelector('[data-act=queue-read]');; wait-web document.getElementById('edit-text')?.value === 'queue me' => true;; web-log fillWeb('edit-text','queued update');; $web_add;; web-click document.querySelector('[data-act=queue-save]');; wait-web !document.querySelector('.sheet-queue') => true;; expect-chat-composer independent;; web-click document.querySelector('[data-act=queue]');; wait-web document.querySelector('.queued-text')?.innerText === 'queued update' => true;; web-shot web-queue"
        web_file="web-click document.querySelector('.queued [data-act=preview]');; wait-web document.querySelector('.sheet-preview pre')?.textContent.length===48000 => true;; web-click document.querySelector('[data-act=close-settings]');; web-click document.querySelector('[data-act=queue-read]');; wait-web !!document.querySelector('[data-act=remove-kept]') => true;; web-click document.querySelector('[data-act=remove-kept]');; web-click document.querySelector('[data-act=queue-save]');; wait-web !document.querySelector('.sheet-queue') => true;; web-click document.querySelector('[data-act=queue]');; wait-web !!document.querySelector('[data-act=queue-steer]') && !document.querySelector('.queued .asset') => true"
        web_row="web-click document.querySelector('[data-act=queue-steer]');; wait-web document.querySelector('main').innerText.includes('Applied queued update') => true;; expect-chat-queued 0;; expect-chat-composer independent;; web-log fillWeb('prompt-input','');; sleep 700"
        paused_queue="chat-send from queue;; wait-shown chat-queued-card;; wait-web !!document.querySelector('[data-act=queue]') => true;; web-click document.querySelector('#control [data-act=interrupt]');; wait-chat-state idle;; wait-web !document.querySelector('[data-act=interrupt]') && !!document.querySelector('[data-act=queue]') => true;; web-click document.querySelector('[data-act=queue]');; wait-web !!document.querySelector('[data-act=resume-queue]') => true;; web-click document.querySelector('[data-act=resume-queue]');; wait-chat-reply Native chat reply;; expect-chat-queued 0"
        run companion-web-chat 130 "$connect;; $answer;; $remote;; $approval;; $retain;; $offline;; $conflict;; $cancel;; $repository;; $web_steer;; $web_queue;; $web_edit;; $web_file;; $web_row;; $paused_queue;; $branches;; web-click document.querySelector('[data-act=back]');; web-click document.querySelector('[data-act=open-spawn]');; wait-web document.querySelectorAll('.sheet [data-act=choose]').length === 4 => true;; sleep 350;; web-shot web-spawn;; $worktree;; action toggle-companion;; quit"
    fi
    # A plain shell must never execute generated agent instructions. In a chat,
    # context from other panels must not consume the draft or leak attachments.
    panel_draft="$draft;; chat-attach $WORK/drop me.png;; expect-chat-attachments 1"
    keep_draft="expect-chat-composer unsent draft;; expect-chat-attachments 1"
    editor_ask="open-file $P1/notes.txt;; sleep 700;; action ask-selection;; wait-shown editor-ask-input;; click editor-ask-input;; keys panel-audit-editor;; click editor-ask-send;; wait-chat-reply Received editor selection;; $keep_draft"
    queued_fix="ship-ask-fix panel-audit-commit;; expect-chat-queued 1;; $keep_draft;; click chat-btn-deny;; wait-chat-reply Received commit failure;; expect-chat-queued 0;; $keep_draft"
    run native-chat-find 45 "$turn;; action new-tab;; wait-tabs 0:2 1:3 2:4;; sleep 500;; action find-all;; wait-shown palette;; keys Native chat reply;; wait-shown palette-row:0;; key enter;; wait-shown chat-search-bar;; wait-shown chat-find:0:1;; expect-native-chat codex;; key esc;; wait-hidden chat-search-bar;; quit"
    run native-chat-panels 65 "$start;; expect-shell-reject-prompt;; action new-chat;; wait-chat-ready;; wait-shown chat-composer;; $panel_draft;; $editor_ask;; chat-send card-deny;; wait-chat-state approval;; wait-shown chat-btn-deny;; $panel_draft;; $queued_fix;; quit"
    # A short split with a queued message and a draft image still needs an actionable approval.
    small_card="$launch;; chat-set-mode untrusted;; chat-send card-deny;; wait-chat-state approval;; chat-send queued;; expect-chat-queued 1;; $panel_draft;; action split-down;; sleep 800;; focus-pane 0;; wait-shown chat-card-toggle"
    run native-chat-compact-card 50 "$small_card;; expect-height chat-action-card 132 320;; sleep 300;; shot chat-compact-card;; click chat-card-toggle;; wait-shown chat-composer;; $keep_draft;; click chat-card-toggle;; wait-shown chat-btn-deny;; click chat-btn-deny;; wait-chat-reply Native chat reply;; expect-chat-contains Resolved 703;; expect-chat-queued 0;; $keep_draft;; quit"
    approval="sleep 1000;; action add-project $R;; sleep 1300;; action new-chat;; wait-chat-ready;; chat-set-mode on-request;; sleep 300;; chat-send approval fixture"
    approval="$approval;; wait-chat-reply Child stopped safely;; expect-hidden chat-btn-deny;; expect-hidden chat-btn-allow"
    approval="$approval;; chat-send noninteractive fixture"
    TERNARYCODE_AGENT_HOME="$WORK/native" TC_LONG_CARD=1 TERNARYCODE_DEV_WAIT=18 run native-chat-child-approval 65 "$approval;; wait-chat-reply Sandbox preserved;; expect-hidden chat-btn-allow;; expect-hidden worker-row:5;; expect-hidden session-pane:5;; expect-hidden sidebar-worktree:4;; shot child-no-approval;; quit"
    run native-chat-question-history 50 "$launch;; chat-send long question fixture;; wait-shown chat-q-opt-0;; click chat-q-opt-0;; wait-shown chat-answer-caption;; expect-height chat-answer-caption 32 230;; sleep 500;; shot question-history;; quit"
    auto="$WORK/native-accounts"
    mkdir -p "$auto/one" "$auto/two" "$WORK/data-native-chat-limit"
    for id in one two; do printf '{"access_token":"fixture"}\n' > "$auto/$id/auth.json"; done
    cat > "$WORK/data-native-chat-limit/settings.json" <<JSON
{"profiles":[{"id":"one","agent":"codex","config_dir":"$auto/one","fallback_order":1},{"id":"two","agent":"codex","config_dir":"$auto/two","fallback_order":2}],
 "presets":[{"id":"codex","name":"Codex","agent":"codex","command":"$WORK/native/codex"}],
 "integrations":{"codex":"off"},"browser_agents":false,"failover":{"mode":"auto","cross_provider":false}}
JSON
    limit_turn="$launch;; expect-chat-settings model=gpt-6.3-astra effort=high;; sleep 1400;; click chat-composer;; keys continue work;; click chat-send;; wait-chat-state running;; $draft;; wait-chat-failover one two;; wait-chat-ready;; wait-chat-state idle;; wait-pane-mode chat;; expect-chat-profile two"
    missing="$WORK/data-native-chat-limit-missing"
    mkdir -p "$missing"
    cp "$WORK/data-native-chat-limit/settings.json" "$missing/"
    cat > "$WORK/data-native-chat-limit/profile_sdk_cache.json" <<JSON
{"codex:two":{"default_model":"gpt-6-luna","models":[{"id":"gpt-6-luna","label":"Luna","tag":null,"efforts":["low"]}],"efforts":["low"]}}
JSON
    TERNARYCODE_AGENT_HOME="$auto" run native-chat-limit 50 "$limit_turn;; expect-native-chat codex 11111111-2222-3333-4444-555555555555;; expect-chat-contains Resumed on two;; expect-chat-contains Auto-switched from one to two;; expect-chat-settings model=gpt-6.3-astra effort=high;; expect-chat-composer unsent draft;; restart-in-place;; sleep 2400;; wait-chat-ready;; expect-chat-contains Auto-switched from one to two;; expect-chat-contains out of credits;; expect-chat-notes 2;; restart-in-place;; sleep 2400;; wait-chat-ready;; expect-chat-notes 2;; quit"
    mkdir -p "$WORK/data-native-chat-limit-late"
    cp "$WORK/data-native-chat-limit/settings.json" "$WORK/data-native-chat-limit-late/"
    late="$launch;; set-failover manual;; sleep 1400;; chat-send continue work;; wait-chat-state running;; $draft;; wait-chat-state idle;; expect-chat-profile one;; expect-chat-contains out of credits"
    TERNARYCODE_AGENT_HOME="$auto" run native-chat-limit-late 55 "$late;; set-failover auto;; wait-chat-failover one two;; wait-chat-ready;; wait-chat-reply Resumed on two;; expect-chat-settings model=gpt-6.3-astra effort=high;; expect-chat-composer unsent draft;; quit"
    mkdir -p "$WORK/data-native-chat-limit-compact"
    cp "$WORK/data-native-chat-limit/settings.json" "$WORK/data-native-chat-limit-compact/"
    touch "$auto/compact-test"
    TERNARYCODE_AGENT_HOME="$auto" run native-chat-limit-compact 55 "$launch;; sleep 1400;; chat-send initial message;; wait-chat-reply Ready to compact;; wait-chat-state idle;; chat-send /compact;; wait-chat-state running;; $draft;; wait-chat-failover one two;; wait-chat-ready;; wait-chat-state idle;; expect-chat-profile two;; expect-native-chat codex 11111111-2222-3333-4444-666666666666;; expect-chat-settings model=gpt-6.3-astra effort=high;; expect-chat-composer unsent draft;; expect-file $auto/two/compact-called compacted;; quit"
    rm -f "$auto/compact-test"
    touch "$auto/two/luna-only"
    TERNARYCODE_AGENT_HOME="$auto" run native-chat-limit-missing 50 "$limit_turn;; expect-chat-contains does not list gpt-6.3-astra;; expect-chat-settings model=gpt-6.3-astra;; wait-shown toast:0;; click chat-send;; wait-shown chat-model:gpt-6-luna;; shot missing-selection;; expect-chat-composer unsent draft;; click chat-model:gpt-6-luna;; sleep 350;; click chat-send;; wait-chat-reply Resumed on two;; expect-native-chat codex 11111111-2222-3333-4444-555555555555;; quit"
    rich="chat-demo rich;; sleep 500;; shot native-rich;; expect-shown chat-code-copy;; expect-shown chat-table-copy;; expect-chat-settings font=14 terminal-font=13"
    zoom="action font-bigger;; sleep 250;; expect-chat-settings font=15 terminal-font=13;; action font-smaller;; sleep 250;; expect-chat-settings font=14 terminal-font=13"
    chat_size="action settings;; sleep 350;; click settings:Appearance;; sleep 250;; key cmd+f;; sleep 200;; keys Chat font size;; sleep 450;; mouse down chat-font-size@0.89,0.5;; mouse up chat-font-size@0.89,0.5;; sleep 1200;; expect-chat-settings font=14.5 terminal-font=13;; key esc;; sleep 300;; action font-reset;; sleep 250;; expect-chat-settings font=14 terminal-font=13"
    onboarding="expect-shown chat-onboarding;; expect-hidden chat-more;; click chat-trigger-mode;; wait-shown chat-permission-on-request;; expect-hidden chat-permission-plan;; key esc;; click chat-work-mode;; wait-shown chat-option-Plan;; click chat-option-Plan;; sleep 300;; expect-hidden chat-trigger-mode;; click chat-work-mode;; wait-shown chat-option-Agent;; click chat-option-Agent;; sleep 300;; $change;; click chat-provider:claude;; sleep 500;; wait-chat-ready;; expect-native-chat claude;; expect-shown chat-onboarding;; wait-shown chat-provider:codex;; click chat-provider:codex;; sleep 500;; wait-chat-ready;; key esc;; expect-shown chat-onboarding"
    run native-chat-dictation 35 "$launch;; $draft;; chat-demo dictation;; wait-shown chat-dictation-pause;; shot native-dictation;; click chat-dictation-pause;; click chat-dictation-cancel;; wait-shown chat-composer;; expect-chat-composer unsent draft;; chat-demo dictation-failed;; wait-shown chat-dictation-retry;; sleep 600;; shot native-dictation-retry;; click chat-dictation-retry;; wait-hidden chat-dictation-retry;; wait-shown chat-dictation-accept;; click chat-dictation-accept;; wait-shown chat-composer;; expect-chat-composer unsent draft Check the mobile layout.;; wait-chat-state idle;; quit"
    run native-chat-unicode 55 "$launch;; chat-send unicode-case 👋🏽 你好;; wait-chat-reply Penyimpanan;; wait-chat-state idle;; wait-shown chat-unicode;; sleep 600;; shot native-unicode;; chat-demo theme-light;; sleep 400;; shot native-unicode-light;; click chat-link-0;; wait-editor notes v1;; quit"
    run native-chat-ui 80 "$launch;; sleep 400;; $onboarding;; shot native-empty;; wait-shown chat-mic;; click chat-btn-plus;; wait-shown chat-attach-file;; expect-shown chat-attach-mention;; expect-shown chat-attach-slash;; expect-hidden chat-branch;; shot native-add;; key esc;; expect-hidden chat-new;; click chat-find;; wait-shown chat-search-bar;; key esc;; wait-hidden chat-search-bar;; expect-hidden chat-more;; expect-hidden stage-rename-pane;; double-click tab:1;; wait-shown dialog-ok;; keys Native chat preview;; click dialog-ok;; sleep 1300;; expect-dialog closed;; expect-file $WORK/data-native-chat-ui/workspace.json Native chat preview;; chat-demo review-plan;; sleep 450;; shot native-review;; wait-shown chat-plan-approve;; $draft;; click chat-plan-approve;; sleep 750;; wait-chat-state idle;; expect-chat-contains Native chat reply;; expect-chat-settings mode=on-request;; expect-chat-composer unsent draft;; chat-demo conversation;; sleep 450;; expect-chat-aligned;; shot native-feed;; chat-demo plan-and-queue;; sleep 450;; shot native-plan;; chat-demo clear-overlays;; chat-demo approval;; sleep 450;; expect-approval-unclipped;; shot native-approval;; chat-demo clear-overlays;; click chat-trigger-model;; wait-shown chat-provider:claude;; sleep 400;; shot native-model;; expect-chat-picker-layout;; click chat-account;; wait-shown chat-option-agy1;; shot native-accounts;; expect-chat-picker-layout;; key esc;; wait-shown chat-model:gemini-3-pro;; key esc;; click chat-trigger-effort;; wait-shown chat-effort-low;; click chat-effort-low;; sleep 350;; expect-chat-settings effort=low;; key esc;; $rich;; $zoom;; $chat_size;; quit"
    density="action settings;; sleep 350;; click settings:Appearance;; sleep 250;; key cmd+f;; sleep 200;; keys Session rows;; sleep 450;; wait-shown session-rows"
    layout="expect-hidden subagents:3;; expect-hidden session-pane:4;; expect-above session-pane:5 session-pane:2;; expect-session-rows detail;; click project-fold:1;; wait-hidden session-pane:3;; expect-hidden subagents:3;; click project-fold:1;; wait-shown session-pane:5"
    layout="$layout;; $density;; mouse down session-rows@0.75,0.5;; mouse up session-rows@0.75,0.5;; sleep 250;; key esc;; sleep 400;; expect-session-rows compact;; shot native-tree-compact"
    # Pre-chat workspace. Preserve the child relationship and exact session IDs.
    # Worker 5 cannot reconnect (the fixture returns test-agy). Its report must survive.
    cat > "$WORK/data-native-chat-legacy/workspace.json" <<JSON
{"projects":[{"id":1,"name":"alpha","path":"$P1","tabs":[
 {"layout":{"pane":2},"focused":2},{"layout":{"pane":3},"focused":3},{"layout":{"pane":4},"focused":4},{"layout":{"pane":5},"focused":5}],
 "active_tab":2,"panes":[{"id":2},{"id":3,"agent":"codex","preset":"codex","session_id":"11111111-2222-3333-4444-555555555555"},
 {"id":4,"agent":"antigravity","preset":"antigravity","title":"Legacy child","session_id":"test-agy",
 "worker":{"parent":3,"provider":"antigravity","model":"gemini-4-hydrogen-low"}},
 {"id":5,"agent":"antigravity","preset":"antigravity","title":"Offline child","session_id":"offline-agy",
 "worker":{"parent":3,"provider":"antigravity","model":"gemini-4-hydrogen-low"}}]}],"active":1,"view":"focus","next_id":6}
JSON
    legacy_home="$WORK/legacy-home"
    legacy_dir="$legacy_home/.codex/sessions/2026/12/01"
    mkdir -p "$legacy_dir"
    cat > "$legacy_dir/rollout-11111111-2222-3333-4444-555555555555.jsonl" <<'LOG'
{"type":"event_msg","payload":{"type":"user_message","message":"Initial task"}}
{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"McpToolCall","server":"ternarycode","tool":"agent_spawn","status":"completed","result":{"content":[{"type":"text","text":"{\"created\":[4],\"workers\":[{\"id\":4,\"title\":\"Legacy child\"}]}"}]}}}}
{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"McpToolCall","server":"ternarycode","tool":"agent_status","status":"completed","result":{"content":[{"type":"text","text":"{\"workers\":[{\"id\":4,\"state\":\"done\",\"report\":\"Legacy result\"}]}"}]}}}}
{"type":"event_msg","payload":{"type":"user_message","message":"Later task"}}
{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"McpToolCall","server":"ternarycode","tool":"agent_spawn","status":"completed","result":{"content":[{"type":"text","text":"{\"created\":[5],\"workers\":[{\"id\":5,\"title\":\"Offline child\"}]}"}]}}}}
{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"McpToolCall","server":"ternarycode","tool":"agent_status","status":"completed","result":{"content":[{"type":"text","text":"{\"workers\":[{\"id\":5,\"state\":\"done\",\"report\":\"Legacy result\"}]}"}]}}}}
{"type":"event_msg","payload":{"type":"user_message","message":"Current task"}}
LOG
    TERNARYCODE_AGENT_HOME="$legacy_home" TERNARYCODE_DEV_WAIT=8 run native-chat-legacy 50 "sleep 1400;; wait-chat-ready;; expect-hidden session-pane:4;; wait-shown chat-agent:worker-4;; click chat-agent:worker-4;; wait-shown chat-agent-close;; sleep 1000;; expect-inline 4 test-agy;; click chat-agent-close;; wait-chat-ready;; expect-native-chat codex 11111111-2222-3333-4444-555555555555;; expect-anchored-task 4 Initial task;; expect-anchored-task 5 Later task;; restart-in-place;; sleep 2400;; wait-chat-ready;; expect-anchored-task 4 Initial task;; expect-anchored-task 5 Later task;; click session-pane:2;; wait-pane-mode terminal;; keys echo LEGACY-SHELL-OK\r;; wait-screen LEGACY-SHELL-OK;; quit"
    agy_child="expect-hidden session-pane:4;; wait-shown chat-agent:worker-4;; click chat-agent:worker-4;; wait-shown chat-agent-close;; sleep 1200"
    TERNARYCODE_AGENT_HOME="$WORK/native" TERNARYCODE_DEV_WAIT=8 run native-chat-agy 55 "$launch;; click chat-composer;; keys agy fixture;; click chat-send;; wait-chat-reply Agy ready 4;; $agy_child;; expect-inline 4 AGY-FIRST;; shot agy-child;; click chat-agent-close;; wait-chat-reply Child returned without a report;; wait-chat-ready;; expect-native-chat codex;; click chat-composer;; keys agy follow;; expect-chat-composer agy follow;; click chat-send;; sleep 800;; expect-chat-composer;; wait-chat-reply Follow-up sent;; expect-hidden session-pane:4;; click chat-subsessions;; wait-shown subsession:worker-4;; click subsession:worker-4;; wait-shown chat-agent-close;; sleep 1200;; expect-inline 4 AGY-SECOND;; quit"
    tree="$launch;; click chat-composer;; keys tree fixture;; click chat-send;; wait-chat-reply Tree ready 4;; $draft;; wait-chat-reply Parent answered;; expect-chat-composer unsent draft;; click chat-composer;; key cmd+a;; key backspace;; sleep 600;; wait-chat-state idle;; expect-chat-contains Tree ready 4;; wait-shown chat-agents;; expect-hidden subagents:3;; expect-hidden session-pane:4;; shot native-tree-turn"
    inspector="expect-agent-header;; click chat-subsessions;; wait-shown subsession:worker-4;; sleep 350;; expect-height agent-menu 210 260;; shot subsessions-active;; click subsession:worker-4;; wait-shown chat-agent-close;; expect-native-chat codex;; expect-inline 4 TREE-WORKER;; expect-hidden worker-control:4;; shot native-child;; expect-shown chat-agent-report-copy;; click chat-agent-next;; wait-hidden chat-agent-report-copy;; click chat-agent-prev;; wait-shown chat-agent-report-copy;; click chat-agent-close;; wait-hidden chat-agent-close"
    branch_tree="click chat-history;; wait-shown chat-branch;; click chat-branch;; wait-chat-ready;; wait-shown session-pane:5;; shot native-tree;; $layout;; click session-fold:3;; expect-hidden session-pane:5;; click session-fold:3;; click session-pane:3;; wait-chat-ready"
    TERNARYCODE_AGENT_HOME="$WORK/native" TERNARYCODE_DEV_WAIT=10 run native-chat-workflow 50 "$start;; action run claude;; wait-chat-ready;; expect-native-chat claude;; chat-send workflow fixture;; wait-chat-reply Parent response;; wait-shown chat-subsessions;; click chat-subsessions;; wait-shown native-workflow;; expect-shown nested-agent;; shot native-workflow;; click native-workflow;; wait-shown chat-agent-report-copy;; expect-hidden worker-control:4;; quit"
    TC_SLOTS_GATE="$WORK/slots-ready" TERNARYCODE_AGENT_HOME="$WORK/native" TERNARYCODE_DEV_WAIT=45 run native-chat-slots 85 "$launch;; chat-send slot capacity fixture;; wait-chat-reply History releases slots;; wait-shown agent-counts:0:0:10;; quit"
    TERNARYCODE_AGENT_HOME="$WORK/native" TERNARYCODE_DEV_WAIT=18 run native-chat-parent-stop 55 "$launch;; chat-send parent stop fixture;; wait-chat-reply Child ready for interruption;; wait-chat-state idle;; wait-shown chat-subsessions;; click chat-subsessions;; wait-shown stop-all-delegated;; click stop-all-delegated;; wait-shown agent-counts:0:0:1;; chat-send verify parent stop;; wait-chat-reply Interruption confirmed;; quit"
    TERNARYCODE_AGENT_HOME="$WORK/native" TERNARYCODE_DEV_WAIT=18 run native-chat-nesting 50 "$launch;; chat-send delegation guard fixture;; wait-chat-reply Blocked nested delegation;; wait-shown chat-agent:worker-4;; quit"
    TC_LONG_TRANSCRIPT=1 TERNARYCODE_AGENT_HOME="$WORK/native" TERNARYCODE_DEV_WAIT=10 run native-chat-readonly 65 "$tree;; click chat-subsessions;; wait-shown subsession:worker-4;; click subsession:worker-4;; wait-shown chat-agent-header;; wait-shown chat-agent-body;; expect-hidden open-worker:4;; expect-hidden workflow-node:4;; expect-hidden worker-control:4;; expect-inline 4 TREE-WORKER;; expect-above chat-agent-header chat-agent-body;; expect-hidden chat-agent-report-copy;; remember-rects chat-agent-header chat-agent-body;; scroll chat-agent-body -1600;; sleep 650;; wait-shown chat-agent-report-copy;; expect-same-rects chat-agent-header chat-agent-body;; shot worker-read-only;; click chat-agent-close;; wait-hidden chat-agent-header;; expect-hidden session-pane:4;; wait-shown chat-composer;; quit"
    TERNARYCODE_AGENT_HOME="$WORK/native" TERNARYCODE_DEV_WAIT=10 run native-chat-tree 80 "$tree;; $inspector;; $branch_tree;; click chat-history;; wait-shown chat-pop-sessions;; expect-hidden chat-delegate;; key esc;; wait-hidden chat-pop-sessions;; click chat-composer;; keys /clear;; click chat-send;; sleep 500;; expect-hidden chat-agents;; expect-shown session-pane:5;; expect-tree-detached 4 5;; quit"
    if [ "$(uname)" = Darwin ] && { [ -z "$ONLY" ] || [[ "companion-web-agents" == *"$ONLY"* ]]; }; then
        python3 - "$WORK/data-companion-web-agents/settings.json" <<'PYAGENT'
import json, socket, sys
with socket.socket() as sock:
    sock.bind(("127.0.0.1", 0))
    data = json.load(open(sys.argv[1]))
    data["companion"] = dict(port=sock.getsockname()[1], relay_enabled=False, enabled=False)
    with open(sys.argv[1],"w") as f:
        json.dump(data, f)
PYAGENT
        remote="action toggle-companion;; sleep 900;; action open-companion-web;; wait-browser TernaryCode Companion;; wait-web !!document.querySelector('[data-act=focus]') => true;; wait-web !document.querySelector('[data-act=focus][data-id=\"4\"]') => true;; web-click document.querySelector('[data-act=focus]')"
        detail="web-log document.getElementById('phone').style.width='320px';; wait-web document.querySelectorAll('.task-row').length => 3;; web-click document.querySelector('[data-act=agents]');; wait-web document.querySelectorAll('.agent-entry').length => 3;; web-click document.querySelector('.agent-entry');; wait-web !!document.querySelector('.task-detail') => true;; web-click document.querySelector('[data-act=close-settings]');; wait-web !!document.querySelector('.sheet-agents') => true;; web-click document.querySelector('[data-act=close-settings]');; web-click document.querySelector('.task-row');; wait-web document.querySelector('.task-detail')?.innerText.includes('Reviewed layout') && document.querySelector('.task-detail').innerText.includes('Sidebar') => true;; wait-web !document.querySelector('.task-detail :is(textarea,input)') && document.querySelector('.task-detail').scrollWidth<=320 => true;; web-shot agent-phone"
        swipe="web-log (()=>{const el=document.querySelector('.task-summary'); for(const [kind,x] of [['touchstart',230],['touchend',80]]){ const pt={clientX:x,clientY:130}; el.dispatchEvent(Object.assign(new Event(kind,{bubbles:true}),{touches:kind==='touchstart'?[pt]:[],changedTouches:[pt]})); }return true;})()"
        navigate="wait-web document.querySelector('[aria-label=\"Previous task\"]')?.disabled => true;; $swipe;; wait-web document.querySelector('.task-detail h2')?.innerText.includes('Inspect panel') => true;; web-click document.querySelector('[aria-label=\"Previous task\"]');; wait-web document.querySelector('[aria-label=\"Previous task\"]')?.disabled => true;; web-click document.querySelector('[aria-label=\"Next task\"]');; wait-web document.querySelector('.task-detail h2')?.innerText.includes('Inspect panel') => true;; web-click document.querySelector('[data-act=close-settings]');; wait-web !document.querySelector('.task-detail') => true"
        escalate="chat-send export fixture;; wait-chat-reply Please choose PDF or HTML;; wait-web document.querySelector('.task-row')?.innerText.includes('Waiting for parent') && !document.querySelector('#question') => true;; web-click document.querySelector('.task-row');; wait-web document.querySelector('.task-detail')?.innerText.includes('Which export format?') => true;; web-click document.querySelector('[data-act=close-settings]')"
        resolve="chat-send choose HTML;; wait-web document.querySelector('.task-row')?.innerText.includes('Completed') => true;; web-click document.querySelector('.task-row');; wait-web document.querySelector('.task-detail')?.innerText.includes('Export format confirmed') => true"
        TERNARYCODE_AGENT_HOME="$WORK/native" TERNARYCODE_DEV_WAIT=10 run companion-web-agents 75 "$tree;; $remote;; $detail;; $navigate;; $escalate;; $resolve;; action toggle-companion;; quit"
    fi
    mkdir -p "$WORK/pick/one" "$WORK/pick/two"
    cat > "$WORK/data-native-chat-pick/settings.json" <<JSON
{"profiles":[{"id":"one","agent":"codex","config_dir":"$WORK/pick/one"},{"id":"two","agent":"codex","config_dir":"$WORK/pick/two"}],
 "presets":[{"id":"codex","name":"Codex","agent":"codex","command":"$WORK/native/codex"}],"browser_agents":false}
JSON
    run native-chat-pick 40 "$launch;; $draft;; click chat-trigger-model;; wait-shown chat-account;; click chat-account;; wait-shown chat-option-two;; click chat-option-two;; sleep 600;; wait-chat-ready;; expect-chat-profile two;; expect-chat-composer unsent draft;; expect-chat-notes 0;; expect-shown chat-onboarding;; quit"
    long_list="expect-hidden chat-subsessions;; expect-shown chat-find;; chat-demo many-agents;; wait-shown chat-subsessions;; expect-shown agent-counts:2:0:10;; expect-agent-header;; click chat-subsessions;; wait-shown agent-row:true:0;; sleep 350;; expect-height agent-menu 330 340;; expect-hidden agent-row:false:9;; shot agents-top"
    run native-chat-agents 45 "$launch;; $long_list;; scroll agent-menu -900;; sleep 650;; wait-shown agent-row:false:9;; expect-hidden agent-row:true:0;; expect-height agent-menu 330 340;; shot agents-bottom;; click agent-row:false:9;; wait-shown chat-agent-close;; quit"
    images="chat-attach $ROOT/site/assets/img/og.png;; chat-attach $ROOT/assets/icon_256.png;; chat-attach $ROOT/assets/agents/claude.png"
    image_row="wait-shown chat-attach-chip-2;; expect-chat-thumbnails chat-attach-chip;; chat-send images;; wait-chat-reply Native chat reply;; wait-shown chat-image-2;; expect-chat-thumbnails chat-image"
    restart_images="$launch;; $images;; $image_row;; $draft;; chat-attach $ROOT/assets/icon_256.png;; sleep 350;; shot restore-before;; restart-in-place;; sleep 2000;; wait-chat-ready;; wait-shown chat-image-2;; expect-chat-thumbnails chat-image;; expect-chat-composer unsent draft;; expect-chat-attachments 1;; expect-restored-message;; shot restore-after;; click chat-image-0;; wait-shown chat-lightbox-close;; expect-chat-original $ROOT/site/assets/img/og.png;; key esc"
    restart_queue="click chat-composer;; key cmd+a;; keys wait-for-branch-stop;; key enter;; wait-shown chat-steer-ready;; chat-attach $ROOT/assets/icon_256.png;; chat-send queue file;; chat-send queue final;; expect-chat-queued 2;; sleep 950;; restart-in-place;; sleep 2000;; wait-chat-ready;; wait-shown chat-queue-resume;; expect-chat-queued 2;; expect-restored-queue;; shot restore-queue"
    TC_RESTART_FIXTURE=1 TERNARYCODE_AGENT_HOME="$WORK/restore-home" run native-chat-restart 70 "$restart_images;; $restart_queue;; quit"
    # Older workspace with neither attachment metadata nor the pasted file.
    if [ -z "$ONLY" ] || [[ "native-chat-old-images" == *"$ONLY"* ]]; then
        old="$WORK/old-images"
        python3 - "$old" "$WORK/data-native-chat-old-images" "$P1" "$ROOT/assets/icon_256.png" <<'FIXTURE'
import base64, json, sys
from pathlib import Path
home, data, project, image = map(Path, sys.argv[1:])
sid = "11111111-2222-3333-4444-555555555555"
pane = dict(id=3, agent="codex", preset="codex", session_id=sid, mode="chat", chat=dict(agent="codex",session_id=sid))
p = dict(id=1, name="alpha", path=str(project), tabs=[dict(layout=dict(pane=3),focused=3)], active_tab=0, panes=[pane])
(data/"workspace.json").write_text(json.dumps(dict(projects=[p],active=1,view="grid",next_id=4)))
folder = home/".codex/sessions/2026/12/02"
folder.mkdir(parents=True,exist_ok=True)
content = [dict(type="input_text", text='<image name=[Image #1] path="/missing original/clipboard-1.png">'),
           dict(type="input_image", image_url="data:image/png;base64,"+base64.b64encode(image.read_bytes()).decode()),
           dict(type="input_text",text="</image>"),dict(type="input_text",text="Check image")]
with (folder/f"rollout-{sid}.jsonl").open("w") as log:
    for role, parts in [("user",content), ("assistant",[dict(type="output_text",text="Restored from disk")])]:
        print(json.dumps(dict(type="response_item",payload=dict(type="message", role=role, content=parts))),file=log)
FIXTURE
        TERNARYCODE_AGENT_HOME="$old" run native-chat-old-images 45 "sleep 1300;; expect-view focus;; wait-chat-ready;; wait-shown chat-image-0;; expect-chat-contains Restored from disk;; click chat-image-0;; wait-shown chat-lightbox-close;; shot legacy-original;; key esc;; quit"
    fi
    run native-chat-images 40 "$launch;; $images;; $image_row;; click chat-image-0;; wait-shown chat-lightbox-close;; expect-chat-original $ROOT/site/assets/img/og.png;; click chat-lightbox-close;; wait-hidden chat-lightbox-card;; click chat-image-2;; wait-shown chat-lightbox-close;; expect-chat-original $ROOT/assets/agents/claude.png;; key esc;; wait-hidden chat-lightbox-card;; quit"
    run native-chat-manual 60 "$turn;; chat-send tolong buka branch session cari berita di luar negeri;; wait-chat-reply Manual branch only;; wait-chat-state idle;; expect-hidden session-pane:4;; expect-hidden chat-more;; $draft;; right-click session-pane:3;; wait-shown session-new-branch;; click session-new-branch;; wait-chat-ready;; wait-shown session-pane:4;; expect-chat-branch;; expect-hidden chat-tree;; chat-send wait-for-branch-stop;; wait-chat-state running;; sleep 400;; click chat-send;; wait-chat-state idle;; click chat-history;; wait-shown chat-pop-sessions;; expect-hidden chat-delegate;; expect-hidden chat-branch;; key esc;; wait-hidden chat-pop-sessions;; chat-send branch spawn check;; wait-chat-reply Branch spawn denied;; expect-hidden chat-subsessions;; right-click session-pane:4;; expect-hidden session-new-branch;; quit"
    TERNARYCODE_AGENT_HOME="$WORK/native" TERNARYCODE_DEV_WAIT=10 run native-chat-timeline 65 "$tree;; restart-in-place;; sleep 2400;; wait-chat-ready;; expect-hidden session-pane:4;; wait-shown chat-agent:worker-4;; click chat-subsessions;; wait-shown subsession:worker-4;; sleep 350;; shot subsessions;; click subsession:worker-4;; wait-shown chat-agent-close;; expect-task-report Reviewed layout;; shot timeline-restored;; quit"
    run native-chat-branch 45 "$turn;; $draft;; click chat-history;; wait-shown chat-branch;; click chat-branch;; sleep 500;; wait-chat-ready;; expect-native-chat codex;; expect-chat-branch;; restart-in-place;; sleep 2400;; wait-chat-ready;; expect-chat-branch;; quit"
    # Only the submitted provider gets the original context and a single timeline note.
    preview="sleep 500;; wait-chat-ready;; expect-chat-composer unsent draft;; expect-hidden chat-handoff-banner;; expect-chat-notes 0"
    back="$turn;; $draft;; $change;; click chat-provider:claude;; $preview;; click chat-provider:codex;; $preview;; key esc;; click chat-send;; wait-chat-reply Original session resumed;; wait-chat-state idle;; expect-chat-notes 0"
    pick="$draft;; $change;; click chat-provider:opencode;; $preview;; expect-native-chat opencode;; click chat-provider:claude;; $preview;; expect-native-chat claude;; key esc;; click chat-send"
    TC_TEST_PICKER=1 run native-chat-switch 50 "$back;; $pick;; wait-chat-reply Received Codex context;; wait-chat-state idle;; expect-chat-contains Context from Codex · Continued with Claude Code;; expect-chat-notes 1;; chat-send next request;; wait-chat-reply No repeat;; expect-chat-notes 1;; quit"
    run native-chat 55 "$turn;; $draft;; $change;; shot e2e-native-model;; expect-chat-picker-layout;; click chat-provider:claude;; sleep 500;; wait-chat-ready;; expect-native-chat claude;; expect-chat-composer unsent draft;; wait-shown chat-provider:antigravity;; click chat-provider:antigravity;; sleep 500;; wait-chat-ready;; expect-native-chat antigravity;; expect-chat-composer unsent draft;; expect-chat-notes 0;; shot e2e-native-handoff;; quit"
    run native-chat-close 40 "$launch;; click chat-composer;; keys hold-for-close-audit;; click chat-send;; sleep 250;; wait-chat-state running;; click tab-close:1;; expect-dialog open;; key esc;; sleep 250;; expect-dialog closed;; wait-chat-state running;; sleep 2200;; wait-chat-state idle;; click chat-composer;; keys unsent close draft;; sleep 250;; click tab-close:1;; expect-dialog open;; key esc;; sleep 250;; expect-dialog closed;; expect-chat-composer unsent close draft;; quit"
    # Exercise a non-default base branch through the project menu and select the agent in chat.
    if selected native-chat-worktree; then
        # Other scenarios can leave tc/* branches in the fixture. Look up the
        # requested base in the same name order as the worktree menu.
        git --no-pager -C "$R" branch worktree-source main || exit 1
        wt_base_index=$(git -C "$R" for-each-ref --format='%(refname:short)' refs/heads/ |
            LC_ALL=C sort | awk '$0 == "worktree-source" { print NR - 1 }') || exit 1
        [[ -n "$wt_base_index" ]] || exit 1
        wt_start="sleep 1000;; action add-project $R;; sleep 1600;; action new-chat;; wait-chat-ready;; click chat-btn-plus;; wait-shown chat-pop-attach;; expect-hidden chat-worktree;; key esc;; right-click project:repo;; wait-shown project-new-terminal;; click project-new-terminal;; wait-pane-mode terminal"
        wt_open="right-click project:repo;; wait-shown project-new-worktree;; click project-new-worktree;; wait-shown worktree-name;; expect-project repo;; expect-hidden run-session"
        wt_create="expect-hidden skip-permissions;; expect-hidden select:worktree-agent;; click select:worktree-base;; wait-shown select-opt:worktree-base:$wt_base_index;; click select-opt:worktree-base:$wt_base_index;; sleep 400;; click worktree-name;; key cmd+a;; keys isolated;; sleep 400;; shot worktree-dialog;; click dialog-ok"
        run native-chat-worktree 65 "$wt_start;; action add-project $P1;; wait-shown project:alpha;; $wt_open;; key esc;; wait-hidden worktree-name;; wait-pane-mode terminal;; $wt_open;; $wt_create;; wait-project isolated;; wait-shown project:isolated;; wait-chat-ready;; expect-native-chat codex;; expect-chat-worktree worktree-source;; expect-file $WORK/repo.worktrees/isolated/keep.txt keep;; sleep 450;; shot worktree-sidebar;; $change;; click chat-provider:claude;; wait-chat-ready;; expect-native-chat claude;; expect-chat-worktree worktree-source;; quit"
    fi
    run native-chat-import 45 "$start;; action run claude;; wait-chat-ready;; expect-native-chat claude;; $draft;; mark-pane;; click chat-history;; wait-shown chat-sess-Current-0;; wait-shown chat-sess-History-1;; sleep 300;; expect-height chat-sess-History-1 47 49;; shot native-sessions;; click chat-session-search;; keys checkout;; wait-shown chat-sess-History-0;; key cmd+a;; key backspace;; wait-shown chat-sess-History-1;; sleep 300;; expect-height chat-sess-History-1 47 49;; key down;; key enter;; sleep 900;; wait-chat-ready;; expect-native-chat claude 11111111-1111-1111-1111-111111111111;; expect-chat-contains fix the checkout;; expect-chat-title fix the checkout;; click chat-history;; wait-shown chat-sess-Open-1;; expect-hidden chat-sess-item-2;; click chat-sess-Open-1;; sleep 400;; expect-focused-marked;; expect-chat-composer unsent draft;; click chat-history;; wait-shown chat-sess-Current-0;; click chat-sess-Current-0;; wait-hidden chat-pop-sessions;; expect-focused-marked;; expect-chat-composer unsent draft;; chat-demo plan-and-queue;; click chat-history;; wait-shown chat-sess-Open-1;; click chat-sess-Open-1;; sleep 350;; click chat-history;; wait-shown chat-sess-Running-1;; shot native-running;; click chat-sess-Running-1;; sleep 300;; expect-focused-marked;; wait-chat-state running;; expect-chat-composer unsent draft;; quit"
    subject="$launch;; click chat-composer;; keys Tolong Rapikan sidebar sesi agar mudah dibaca;; click chat-send;; sleep 750;; wait-chat-state idle;; expect-chat-contains Native chat reply;; expect-chat-title Rapikan sidebar sesi"
    subject="$subject;; click chat-composer;; keys change the subject;; click chat-send;; sleep 750;; wait-chat-state idle;; expect-chat-title Rapikan sidebar sesi"
    run native-chat-restore 55 "$subject;; $draft;; sleep 1000;; restart-in-place;; sleep 2400;; wait-chat-ready;; expect-native-chat codex 11111111-2222-3333-4444-555555555555;; expect-chat-composer unsent draft;; expect-chat-title Rapikan sidebar sesi;; quit"
    unset TERNARYCODE_DEV_CHAT_BIN
fi

run smoke 40 "sleep 1200;; action add-project $P1;; sleep 1500;; keys echo hello-tc\\r;; wait-screen hello-tc;; wait-status idle;; expect-project alpha;; hook-latency claude PermissionRequest needs-input;; hook-latency claude Stop idle|done;; quit"

# Actual PTYs, authenticated socket, MCP and shell fallback; never start a paid CLI.
if [ -z "$ONLY" ] || [[ "team team-restart team-manual team-devin team-manage team-picker team-hookless team-discovery team-questions team-providers team-impact" == *"$ONLY"* ]]; then
    TEAM="$WORK/team"
    mkdir -p "$TEAM/bin" "$WORK/data-team" "$WORK/data-team-restart"
    cp "$ROOT/scripts/e2e-team.py" "$TEAM/bin/claude"
    cp "$ROOT/scripts/e2e-native-chat.py" "$TEAM/bin/native.py"
    chmod +x "$TEAM/bin/claude"
    for cli in codex devin grok agy gemini opencode; do ln -s claude "$TEAM/bin/$cli"; done
    printf '{"presets":[{"id":"claude","name":"Claude","agent":"claude","command":"%s/bin/claude"}],"failover":{"mode":"manual"}}\n' "$TEAM" > "$WORK/data-team/settings.json"
    TERNARYCODE_AGENT_HOME="$TEAM" run team 70 "sleep 1000;; action add-project $P1;; sleep 1500;; keys python3 $ROOT/scripts/e2e-team.py parent\\r;; wait-tabs 0:2 1:3 2:4 3:5;; wait-screen TEAM-OK;; expect-shown session-pane:3;; expect-shown session-pane:4;; expect-shown session-pane:5;; shot e2e-team;; click session-pane:4;; wait-pane-mode chat;; expect-chat-contains Usage limit reached;; click session-pane:2;; wait-screen TEAM-OK;; keys python3 $ROOT/scripts/e2e-team.py close\\r;; wait-screen CLOSE-OK;; wait-tabs 0:2 1:3 2:5;; expect-hidden session-pane:4;; quit"
    if [ -f "$WORK/data-team/workspace.json" ]; then
        cp "$WORK/data-team/"{settings,workspace}.json "$WORK/data-team-restart/"
        run team-restart 40 "sleep 1800;; wait-tabs 0:2 1:3 2:5;; keys python3 $ROOT/scripts/e2e-team.py restored\\r;; wait-screen RESTORE-OK;; click session-pane:3;; wait-chat-ready;; expect-native-chat claude video-3;; expect-chat-settings model=sonnet effort=high;; expect-shown worker-read-only:3;; expect-hidden worker-control:3;; expect-hidden chat-composer;; expect-shown session-pane:5;; click session-pane:5;; sleep 400;; expect-hidden resume:5;; quit"
    fi
    printf 'export PATH="%s/bin:$PATH"\n' "$TEAM" > "$TEAM/.zshrc"
    ZDOTDIR="$TEAM" run team-manual 45 "sleep 1000;; action add-project $P1;; sleep 1500;; keys export PATH=$TEAM/bin:/usr/bin:/bin; claude --version-check-test; codex --version-check-test; devin --version-check-test; grok --version-check-test\\r;; wait-screen MANUAL-claude;; wait-screen MANUAL-codex;; wait-screen MANUAL-devin;; wait-screen MANUAL-grok;; quit"
    mkdir -p "$WORK/data-team-devin"
    printf '{"presets":[{"id":"devin","name":"Devin","agent":"devin","command":"%s/bin/devin"}],"failover":{"mode":"manual"}}\n' "$TEAM" > "$WORK/data-team-devin/settings.json"
    TERNARYCODE_AGENT_HOME="$TEAM" run team-devin 40 "sleep 1000;; action add-project $P1;; sleep 1500;; keys python3 $ROOT/scripts/e2e-team.py devin-parent\\r;; wait-screen DEVIN-OK;; wait-tabs 0:2;; expect-hidden session-pane:3;; quit"
    mkdir -p "$WORK/data-team-manage" "$WORK/data-team-picker"
    cat > "$WORK/data-team-manage/settings.json" <<JSON
{"worker_full_access":false,"presets":[
 {"id":"devin","name":"Devin","agent":"devin","command":"$TEAM/bin/devin"},
 {"id":"claude","name":"Claude","agent":"claude","command":"$TEAM/bin/claude"},
 {"id":"codex","name":"Codex","agent":"codex","command":"$TEAM/bin/codex -m old -c model_reasoning_effort=low"},
 {"id":"antigravity","name":"Antigravity","agent":"antigravity","command":"$TEAM/bin/agy --model old --effort xhigh"},
 {"id":"opencode","name":"OpenCode","agent":"opencode","command":"$TEAM/bin/opencode"},
 {"id":"gemini","name":"Gemini","agent":"gemini","command":"$TEAM/bin/gemini"}],"failover":{"mode":"manual"}}
JSON
    cp "$WORK/data-team-manage/settings.json" "$WORK/data-team-picker/settings.json"
    mkdir -p "$WORK/data-team-providers" "$TEAM/lib/node_modules/demo-agent"
    printf '{"presets":[{"id":"studio","name":"Studio CLI","agent":"custom","command":"%s/bin/studio-cli","env":{"TEST_PRESET":"private-test-value"}}]}\n' "$TEAM" > "$WORK/data-team-providers/settings.json"
    cp "$TEAM/bin/claude" "$TEAM/bin/studio-cli"
    cp "$TEAM/bin/claude" "$TEAM/lib/node_modules/demo-agent/demo-agent"
    ln -s ../lib/node_modules/demo-agent/demo-agent "$TEAM/bin/demo-agent"
    printf '{"description":"Example coding agent","bin":{"demo-agent":"demo-agent"}}\n' > "$TEAM/lib/node_modules/demo-agent/package.json"
    TC_TEST_PROVIDERS=1 TERNARYCODE_AGENT_HOME="$TEAM" TERNARYCODE_DEV_WAIT=25 run team-providers 65 "sleep 1000;; action add-project $P1;; sleep 1400;; keys python3 $ROOT/scripts/e2e-team.py providers $TEAM/bin\\r;; wait-screen MISSING-OK;; wait-screen CATALOG-OK;; wait-screen DYNAMIC-OK;; wait-tabs 0:2;; expect-hidden session-pane:3;; quit"
    mkdir -p "$WORK/data-team-questions"
    cp "$WORK/data-team-manage/settings.json" "$WORK/data-team-questions/settings.json"
    TC_TEST_QUESTIONS=1 TERNARYCODE_AGENT_HOME="$TEAM" TERNARYCODE_DEV_WAIT=20 run team-questions 65 "sleep 1000;; action add-project $P1;; sleep 1300;; keys python3 $ROOT/scripts/e2e-team.py questions\\r;; wait-tabs 0:2 1:3 2:4;; wait-screen MESSAGES-OK;; wait-screen NATIVE-OK;; dump-pane 2;; wait-screen QUESTIONS-OK;; quit"
    TC_TEST_MANAGE=1 TERNARYCODE_AGENT_HOME="$TEAM" TERNARYCODE_DEV_WAIT=20 run team-manage 75 "sleep 1000;; action add-project $P1;; sleep 1500;; keys python3 $ROOT/scripts/e2e-team.py manage\\r;; wait-pane-mode chat;; dump-pane 2;; wait-chat-state question;; click session-pane:2;; wait-screen MANAGE-OK;; wait-tabs 0:2 1:3 2:4;; expect-shown session-pane:3;; expect-hidden session-pane:6;; quit"
    TC_TEST_PICKER=1 TC_TEST_MANAGE=1 TERNARYCODE_AGENT_HOME="$TEAM" run team-picker 50 "sleep 1000;; action add-project $P1;; sleep 1400;; action pick;; wait-shown agent:claude;; expect-shown agent:antigravity;; expect-shown agent:opencode;; expect-hidden agent:devin;; expect-hidden agent:gemini;; click agent:codex;; sleep 300;; click run-model;; wait-shown run-model:gpt-luna;; expect-hidden run-model:hidden;; click run-model:gpt-luna;; wait-shown select:run-effort;; click agent:antigravity;; wait-hidden select:run-effort;; sleep 300;; click run-model;; wait-shown run-model:gemini-4-hydrogen-high;; click run-model-filter;; keys hydrogen high;; sleep 400;; expect-hidden run-model:gemini-4-hydrogen-xhigh;; shot e2e-model-picker;; click run-model:gemini-4-hydrogen-high;; sleep 300;; click dialog-ok;; wait-chat-ready;; expect-native-chat antigravity;; chat-send confirm selection;; wait-chat-reply AGY-FIRST;; quit"
    mkdir -p "$WORK/data-team-impact"
    cp "$WORK/data-team-manage/settings.json" "$WORK/data-team-impact/settings.json"
    run team-impact 30 "sleep 1000;; action add-project $P1;; sleep 1300;; goto $P1/src/main.rs 0 4;; wait-active main.rs;; action ide impact;; sleep 500;; expect-dialog open;; expect-hidden select:delegate-agent;; expect-hidden run-model;; expect-hidden dialog-ok;; key esc;; sleep 300;; expect-dialog closed;; wait-tabs 0:2;; expect-hidden session-pane:3;; quit"
    mkdir -p "$WORK/data-team-discovery" "$WORK/data-team-hookless" "$TEAM/no-hooks"
    sed 's|/bin/gemini|/absent/gemini|' "$WORK/data-team-manage/settings.json" > "$WORK/data-team-discovery/settings.json"
    TERNARYCODE_AGENT_HOME="$TEAM" TERNARYCODE_DEV_WAIT=26 run team-discovery 50 "sleep 1000;; action add-project $P1;; sleep 1300;; keys python3 $ROOT/scripts/e2e-team.py discovery $TEAM/bin\\r;; wait-screen DISCOVERY-OK;; dump-pane 2;; wait-tabs 0:2;; quit"
    cp "$WORK/data-team-manage/settings.json" "$WORK/data-team-hookless/settings.json"
    TC_TEST_MANAGE=1 TERNARYCODE_AGENT_HOME="$TEAM" run team-hookless 40 "sleep 1000;; action add-project $P1;; sleep 1300;; keys python3 $ROOT/scripts/e2e-team.py hookless\\r;; wait-screen HOOKLESS-OK;; wait-tabs 0:2 1:3;; quit"
fi

# ⌘J jumps to the waiting agent and back; ⌘1 is beta, listed first while it is under Active.
run jump 40 "sleep 1000;; action add-project $P2;; sleep 1000;; action add-project $P1;; sleep 1200;; hook 2 claude Notification permission_prompt;; sleep 400;; wait-queue 1;; action next-attention;; sleep 400;; expect-project beta;; wait-queue 1;; key enter;; sleep 400;; wait-queue 0;; action back-attention;; sleep 400;; expect-project alpha;; action select 0;; sleep 400;; expect-project beta;; quit"

# A question asked in the pane being looked at still waits for the user until it is answered.
run focused-question 40 "sleep 1000;; action add-project $P1;; sleep 1200;; hook 2 claude PermissionRequest;; sleep 400;; wait-queue 1;; expect-hidden approval:2;; expect-shown hide-sidebar;; expect-hidden sidebar-compact;; key enter;; sleep 400;; wait-queue 0;; quit"


# Claude Code typed by hand with no hooks installed: after a few seconds its pane's header says it is not connected.
run unconnected 40 "sleep 1000;; action add-project $P1;; sleep 1200;; keys $WORK/bin/claude 60\\r;; sleep 7000;; expect-shown unconnected:2;; shot e2e-unconnected;; key ctrl+c;; sleep 800;; expect-hidden unconnected:2;; quit"

# Run Agent lists the project's earlier Claude Code sessions.
# Run Agent in a project just opened: the agent starts in its unused shell (no second tab); run
# again, the shell is in use, so it gets a pane of its own. A preset that only echoes.
mkdir -p "$WORK/data-run-here"; printf '{"presets":[{"id":"echoer","name":"Echoer","command":"echo agent-ran-here"}]}\n' > "$WORK/data-run-here/settings.json"
run run-here 40 "sleep 1000;; action add-project $P1;; sleep 1200;; wait-tabs 0:2;; action run echoer;; wait-screen agent-ran-here;; wait-tabs 0:2;; action run echoer;; sleep 800;; wait-tabs 0:2,3;; quit"
# A shell whose startup files ask something first (oh-my-zsh's "Would you like to update? [Y/n]",
# which reads one key): Run Agent waits for the shell's prompt, so the question does not take the
# first letter of the command (`claude` once ran as `laude`); it is typed once answered.
mkdir -p "$WORK/zdot"; printf 'printf "[oh-my-zsh] Would you like to update? [Y/n] "\nread -r -k 1 option\necho\n[[ "$option" == [yY] ]] || echo "[oh-my-zsh] You can update manually by running omz update"\n' > "$WORK/zdot/.zshrc"
mkdir -p "$WORK/data-run-asks"; printf '{"presets":[{"id":"echoer","name":"Echoer","command":"echo agent-ran-$((40+2))"}]}\n' > "$WORK/data-run-asks/settings.json"
export ZDOTDIR="$WORK/zdot"
run run-asks 40 "sleep 1000;; action add-project $P1;; sleep 300;; action run echoer;; wait-screen Would you like to update;; sleep 1500;; expect-screen-count command not found 0;; expect-screen-count agent-ran-42 0;; keys n;; wait-screen agent-ran-42;; expect-screen-count command not found 0;; quit"
unset ZDOTDIR
# Run Agent when the agent's program is not on the PATH: a dialog says how to install it and
# nothing is typed; Run Anyway types the command all the same (an alias the check can't see).
mkdir -p "$WORK/data-agent-missing"; printf '{"presets":[{"id":"codex","name":"Codex","agent":"codex","command":"tc-no-such-agent"}]}\n' > "$WORK/data-agent-missing/settings.json"
run agent-missing 40 "sleep 1000;; action add-project $P1;; sleep 3000;; action run-agent codex;; sleep 600;; expect-dialog open;; expect-shown dialog-anyway;; expect-screen-count tc-no-such-agent 0;; click dialog-anyway;; sleep 500;; expect-dialog closed;; wait-pane-mode chat;; wait-status failed;; expect-chat-contains tc-no-such-agent;; quit"
# Run Agent's first choice in a shell used before: at its prompt with nothing typed, the agent
# starts in it ("This Tab"); with something typed on its command line, in a new tab.
mkdir -p "$WORK/data-run-here-idle"; cp "$WORK/data-run-here/settings.json" "$WORK/data-run-here-idle/settings.json"
run run-here-idle 40 "sleep 1000;; action add-project $P1;; sleep 1200;; wait-tabs 0:2;; keys echo used-before\\r;; wait-screen used-before;; sleep 800;; action run-agent echoer;; wait-screen agent-ran-here;; wait-tabs 0:2;; sleep 800;; keys ls;; sleep 400;; action run-agent echoer;; sleep 800;; wait-tabs 0:2 1:3;; quit"
# A shell an earlier run started (handed over in an update) lacks the variables this run's agent
# flags name: Run Agent starts the agent in a new tab, not there.
mkdir -p "$WORK/data-run-here-adopted"; cp "$WORK/data-run-here/settings.json" "$WORK/data-run-here-adopted/settings.json"
run run-here-adopted 50 "sleep 1000;; action add-project $P1;; sleep 1500;; keys echo before-update\\r;; wait-screen before-update;; restart-in-place;; sleep 2500;; wait-screen before-update;; wait-tabs 0:2;; sleep 800;; action run-agent echoer;; sleep 800;; wait-tabs 0:2 1:3;; wait-screen agent-ran-here;; quit"
# An update restarts the app in place: the panes' programs keep running in the same shell. The
# status and an agent's hook token carry over; a program reading its input (cat) still gets the
# keys; the screen is as it was. Twice, so a run taken over can hand over again.
run restart-in-place 60 "sleep 1000;; action add-project $P1;; sleep 1500;; keys echo marker-one\\r;; wait-screen marker-one;; hook 2 claude PermissionRequest;; wait-status needs-input;; restart-in-place;; sleep 2500;; wait-pane-mode terminal;; wait-screen marker-one;; wait-status needs-input;; hook 2 claude Stop;; wait-status idle|done;; keys echo \$\$ > $WORK/pid-before; cat\\r;; sleep 500;; keys typed-before\\r;; wait-screen typed-before;; restart-in-place;; sleep 2500;; wait-screen typed-before;; keys typed-after\\r;; sleep 400;; key ctrl+d;; sleep 400;; keys [ \"\$(cat $WORK/pid-before)\" = \"\$\$\" ] && echo same-shell-\$((40+2))\\r;; wait-screen same-shell-42;; quit"
run run-agent-sessions 40 "sleep 1000;; action add-project $P1;; sleep 1200;; action pick;; sleep 1000;; expect-dialog open;; expect-hidden session:0;; key down;; sleep 300;; click run-session;; wait-shown session:1;; expect-shown session:0;; expect-hidden session:2;; sleep 300;; shot e2e-run-agent-sessions;; click session:0;; wait-hidden session:0;; expect-dialog open;; key esc;; sleep 300;; expect-dialog closed;; quit"

# A single Claude login, two Codex logins and providers without profiles must
# leave the shell of the dialog and the action targets in exactly the same place.
if [ -z "$ONLY" ] || [[ "run-agent-layout run-agent-layout-small" == *"$ONLY"* ]]; then
    for scenario in run-agent-layout run-agent-layout-small; do
        size="1280,800"
        if [ "$scenario" = run-agent-layout-small ]; then size="720,440"; fi
        mkdir -p "$WORK/data-$scenario"
        cat > "$WORK/data-$scenario/settings.json" <<JSON
{"window":[40,60,$size],"profiles":[{"id":"personal","agent":"claude","use_default_auth":true},{"id":"first","agent":"codex","use_default_auth":true},{"id":"second","agent":"codex","config_dir":"$WORK/second"}],"browser_agents":false}
JSON
        fixed="run-dialog run-options run-command dialog-ok agent:claude"
        rows="$fixed run-model run-session"
        steps="sleep 1000;; action add-project $R;; sleep 1200;; action pick;; wait-shown run-agent-this-folder;; sleep 400;; remember-rects $rows;; expect-hidden select:run-account"
        steps="$steps;; click agent:codex;; wait-shown select:run-account;; sleep 300;; expect-same-rects $rows;; shot e2e-$scenario-codex"
        if [ "$scenario" = run-agent-layout ]; then
            steps="$steps;; click skip-permissions;; sleep 300;; expect-same-rects $rows;; click skip-permissions"
            steps="$steps;; expect-hidden agent:opencode;; expect-hidden agent:devin;; click agent:antigravity;; sleep 350;; expect-same-rects $rows"
        else
            steps="$steps;; expect-hidden skip-permissions;; scroll run-options -600;; wait-shown skip-permissions;; sleep 350;; expect-same-rects $fixed"
        fi
        steps="$steps;; click agent:claude;; sleep 350;; expect-same-rects $rows;; shot e2e-$scenario-claude"
        steps="$steps;; click run-agent-new-wt;; sleep 450;; expect-hidden run-session;; expect-same-rects $fixed;; click run-agent-this-folder;; sleep 350;; expect-same-rects $rows;; key esc;; quit"
        run "$scenario" 60 "$steps"
    done
fi

# Start an agent from the editor, then resume from another account while the first
# terminal is busy. Only the second account owns the searchable session history.
if [ -z "$ONLY" ] || [[ run-agent-codex == *"$ONLY"* ]]; then
    ACC="$WORK/Agent Homes"
    mkdir -p "$WORK/data-run-agent-codex" "$ACC/first" "$ACC/second/sessions/2026/12/01"
    cp "$ROOT/scripts/e2e-native-chat.py" "$WORK/bin/codex"
    chmod +x "$WORK/bin/codex"
    printf '{"access_token":"fixture"}\n' > "$ACC/first/auth.json"
    echo 'cli_auth_credentials_store = "keyring"' > "$ACC/second/config.toml"
    for i in {101..130}; do
        cat > "$ACC/second/sessions/2026/12/01/rollout-$i.jsonl" <<JSON
{"type":"session_meta","payload":{"id":"abc$i","cwd":"$P1","git":{"branch":"dev"}}}
{"type":"event_msg","payload":{"type":"user_message","message":"Review $i"}}
JSON
    done
    cat > "$WORK/data-run-agent-codex/settings.json" <<JSON
{"profiles":[{"id":"first","agent":"codex","config_dir":"$ACC/first"},{"id":"second","agent":"codex","config_dir":"$ACC/second"}],
 "presets":[{"id":"codex","name":"Codex","agent":"codex","command":"$WORK/bin/codex"}],"browser_agents":false}
JSON
    start_codex="sleep 1000;; action add-project $P1;; sleep 1200;; goto $P1/src/main.rs 0 3;; wait-active main.rs;; action pick;; wait-shown agent:codex;; click agent:codex;; sleep 350;; click dialog-ok;; wait-chat-ready;; expect-native-chat codex;; expect-chat-profile first"
    missing_history="chat-send verify account;; wait-chat-reply first new;; click usage-meter;; wait-shown usage-profile:second;; key esc;; action resume-with-profile second;; wait-toast Switch paused;; expect-chat-profile first"
    pick_history="action pick;; wait-shown select:run-account;; click run-session;; sleep 400;; wait-shown session:1;; click session:0;; sleep 300;; click select:run-account;; wait-shown select-opt:run-account:1;; click select-opt:run-account:1;; sleep 500;; click run-session;; wait-shown session:1;; sleep 300;; click run-session-filter;; keys abc123;; wait-shown session-id:abc123;; sleep 300;; shot e2e-run-many;; click session-id:abc123;; wait-hidden session:0;; sleep 400;; click dialog-ok;; wait-tabs 0:2 1:3 2:4;; expect-tab 2;; wait-chat-ready;; expect-native-chat codex abc123;; chat-send verify account;; wait-chat-reply second abc123"
    switch_history="click usage-meter;; wait-shown usage-manage;; click usage-manage;; wait-shown profile-switch:first;; sleep 300;; click profile-switch:first;; wait-shown usage-confirm;; sleep 300;; click usage-confirm;; wait-shown usage-focus:first;; expect-dialog closed;; wait-chat-ready;; expect-native-chat codex abc123;; chat-send verify account;; wait-chat-reply first abc123"
    copy_history="action pick;; wait-shown select:run-account;; sleep 500;; click run-session;; wait-shown session:1;; click run-session-filter;; keys abc124;; wait-shown session-id:abc124;; sleep 300;; click session-id:abc124;; wait-hidden session:0;; sleep 400;; click dialog-ok;; wait-chat-ready;; expect-native-chat codex abc124;; chat-send verify account;; wait-chat-reply first abc124"
    reuse_history="action select-tab 0;; wait-pane-mode terminal;; action pick;; wait-shown select:run-account;; click select:run-account;; wait-shown select-opt:run-account:1;; click select-opt:run-account:1;; sleep 500;; click run-session;; wait-shown session:1;; click run-session-filter;; keys abc124;; wait-shown session-id:abc124;; sleep 300;; click session-id:abc124;; wait-hidden session:0;; sleep 400;; click dialog-ok;; wait-shown usage-focus:second;; wait-chat-ready;; expect-native-chat codex abc124;; chat-send verify account;; wait-chat-reply second abc124;; wait-tabs 0:2 1:3 2:4 3:5"
    TERNARYCODE_DEV_CHAT_BIN="$WORK/bin" run run-agent-codex 80 "$start_codex;; $missing_history;; $pick_history;; $switch_history;; $copy_history;; $reuse_history;; quit"
    if [ -f "$ACC/first/sessions/2026/12/01/rollout-125.jsonl" ]; then
        echo "FAIL  unselected Codex history copied"
        FAIL=$((FAIL + 1))
    fi
    if [ -d "$WORK/data-run-agent-codex/handoffs" ]; then
        echo "FAIL  same-provider switch created a handoff"
        FAIL=$((FAIL + 1))
    fi
fi

# The sidebar's project search: it narrows the list, Enter opens the chosen project and empties
# it, ↓ moves the choice, Esc empties it.
run project-search 40 "sleep 1000;; action add-project $P1;; sleep 1000;; action add-project $P2;; sleep 1200;; expect-project beta;; click project-filter;; sleep 300;; keys alp;; sleep 400;; expect-shown project:alpha;; expect-hidden project:beta;; shot e2e-project-search;; key enter;; sleep 400;; expect-project alpha;; expect-shown project:beta;; click project-filter;; sleep 300;; key down;; key enter;; sleep 400;; expect-project beta;; click project-filter;; sleep 300;; keys zzz;; sleep 400;; expect-hidden project:alpha;; expect-hidden project:beta;; key esc;; sleep 400;; expect-shown project:alpha;; expect-shown project:beta;; quit"

# ⌘-click on a web address opens it, without the brackets and the full stop around it, also in
# a program that takes the mouse (mouse reporting on): the click is not reported to it.
# Even a saved browser_here=false must not send clicked links to the OS.
for name in term-link local-server; do mkdir -p "$WORK/data-$name"; printf '{"browser_here":false}\n' > "$WORK/data-$name/settings.json"; done
URL_A="https://example.com/opened-from-the-terminal-by-cmd-click"
URL_B="https://example.com/opened-while-the-program-takes-the-mouse"
run term-link 40 "sleep 1000;; action add-project $P1;; sleep 1200;; keys clear; for i in 1 2 3 4 5 6; do echo '($URL_A).'; done\\r;; wait-screen opened-from;; sleep 300;; mouse cmd-move pane:2@0.2,0.06;; sleep 300;; mouse cmd-down pane:2@0.2,0.06;; mouse cmd-up pane:2@0.2,0.06;; sleep 500;; wait-browser $URL_A;; action show-browser;; wait-panel hidden;; keys clear; for i in 1 2 3 4 5 6; do echo '($URL_B).'; done; printf '\\033[?1000h'; sleep 30\\r;; wait-screen opened-while;; sleep 300;; mouse cmd-move pane:2@0.2,0.06;; sleep 300;; mouse cmd-down pane:2@0.2,0.06;; mouse cmd-up pane:2@0.2,0.06;; sleep 500;; wait-browser $URL_B;; action show-browser;; wait-panel hidden;; key ctrl+c;; keys printf '\\033[?1000l'\\r;; quit"

# A file dropped on a terminal: its path is typed there, escaped (an agent attaches a screenshot
# that way), and no project is added; a folder dropped on the sidebar becomes a project.
run drop-path 40 "sleep 1000;; action add-project $P1;; sleep 1200;; drop pane:2 $WORK/drop me.png;; wait-screen drop\\ me.png;; expect-project alpha;; drop project-filter $P2;; sleep 1200;; expect-shown project:beta;; quit"

# A dev server that says where it listens: its address shows in the project header while it
# answers, opens on a click, and goes when the server stops.
run local-server 40 "sleep 1000;; action add-project $P1;; sleep 1200;; keys $WORK/bin/serve 47613\\r;; wait-shown server-chip;; shot e2e-local-server;; click server-chip;; sleep 400;; wait-browser http://localhost:47613/;; action show-browser;; wait-panel hidden;; key ctrl+c;; wait-hidden server-chip;; quit"

# Web pages in TernaryCode (macOS): a dev server announced in the terminal (the page served by
# a local web server); its chip opens the page in the project's Browser panel beside the
# terminal, where the web view sits exactly on the page's place; an address typed goes there;
# a new page (⌥⇧⌘B) opens the project's server beside it in the panel; a page tab brings its
# page back. After a restart both pages come back where they were.
if [ "$(uname)" = Darwin ] && { [ -z "$ONLY" ] || [[ "browser-1 browser-2 browser-toolbar browser-agent browser-agent-popup browser-dialogs browser-agent-dialogs browser-agent-human browser-typing browser-isolation browser-agent-show browser-update browser-tools browser-more browser-focus browser-fullscreen browser-popup browser-button browser-panel browser-migrate browser-profiles browser-profiles-2 browser-profiles-old opencode-env split-resize" == *"$ONLY"* ]]; }; then
    SITE="$WORK/site"; mkdir -p "$SITE"
    printf '<!doctype html><title>TC Test Page</title><h1>Hello from the dev server</h1><a href="/second.html">Second page</a>\n' > "$SITE/index.html"
    printf '<!doctype html><title>Second</title><h2>Second page</h2>\n' > "$SITE/second.html"
    WEBPORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
    python3 -m http.server "$WEBPORT" --bind 127.0.0.1 --directory "$SITE" >/dev/null 2>&1 & WEB_PID=$!; disown
    printf '#!/bin/sh\nprintf "  Local:   http://localhost:%%s/\\n" "$1"\nexec sleep 600\n' > "$WORK/bin/announce"; chmod +x "$WORK/bin/announce"
    run browser-1 60 "sleep 1000;; action add-project $P1;; sleep 1200;; keys $WORK/bin/announce $WEBPORT\\r;; wait-shown server-chip;; click server-chip;; wait-browser TC Test Page;; wait-tabs 0:2;; wait-pages 3*;; wait-panel shown;; sleep 500;; expect-web-placed;; web-shot e2e-browser-page;; shot e2e-browser;; click browser-address:3;; sleep 200;; key cmd+a;; keys localhost:$WEBPORT/second.html\\r;; wait-browser Second;; action new-browser-tab;; wait-tabs 0:2;; wait-pages 3,4*;; wait-browser TC Test Page;; sleep 500;; expect-web-placed;; action palette;; sleep 500;; expect-web-hidden;; key esc;; sleep 500;; expect-web-placed;; click browser-more:4;; sleep 400;; expect-web-hidden;; shot e2e-browser-menu;; key esc;; sleep 500;; expect-web-placed;; click page-tab:3;; wait-pages 3*,4;; wait-browser Second;; sleep 500;; expect-web-placed;; quit"
    if selected browser-2; then mkdir -p "$WORK/data-browser-2"; cp "$WORK/data-browser-1/workspace.json" "$WORK/data-browser-2/" || exit 1; fi
    run browser-2 50 "sleep 2000;; expect-project alpha;; wait-tabs 0:2;; wait-pages 3*,4;; wait-panel shown;; wait-browser Second;; sleep 500;; expect-web-placed;; click page-tab:4;; wait-browser TC Test Page;; sleep 500;; expect-web-placed;; quit"

    # An agent using the browser through its tools: the MCP server (`ternarycode-hook mcp`) runs
    # in the pane as an agent starts it, with each tool call piped in (`m NAME` sends
    # NAME.json and writes NAME.out). The first call opens the page beside the pane; the agent
    # clicks, types, reads the console, runs a script, takes a picture, follows a link and
    # comes back. A link to another site asks first (Block); an address elsewhere asked and
    # allowed for the project opens without asking the next time. Take Over answers the call
    # waiting, and the next one, "the user has the browser"; Hand Back lets them through.
    printf '<!doctype html><title>Agent Page</title><h1>Shop</h1><p id="count">Count: 0</p><script>let n = 0; function add() { n++; document.getElementById("count").textContent = "Count: " + n; console.log("clicked", n); }</script><button onclick="add()">Add one</button><input placeholder="Search"><a href="/second.html">Second page</a> <a href="https://example.com/">Elsewhere</a>\n' > "$SITE/agent.html"
    MCP="$WORK/mcp"; mkdir -p "$MCP"
    call() { printf '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"%s","arguments":%s}}\n' "$2" "$3" > "$MCP/$1.json"; }
    call nav browser_navigate "{\"url\":\"localhost:$WEBPORT/agent.html\"}"
    call add browser_click '{"ref":"e1","element":"Add one button"}'
    call typ browser_type '{"ref":"e2","element":"Search field","text":"linen"}'
    call con browser_console_messages '{}'
    call js browser_evaluate '{"function":"() => document.title + \" / \" + n"}'
    call pic browser_take_screenshot '{}'
    call sec browser_click '{"ref":"e3","element":"Second page link"}'
    call bak browser_navigate_back '{}'
    call away browser_click '{"ref":"e4","element":"Elsewhere link"}'
    # Same local fixture, different host. A DNS failure on .invalid can take longer than
    # the test timeout, and reading the previous page doesn't prove that Always worked.
    call inv browser_navigate "{\"url\":\"http://127.0.0.1:$WEBPORT/\"}"
    call inv2 browser_navigate "{\"url\":\"http://127.0.0.1:$WEBPORT/second.html\"}"
    call hold browser_wait_for '{"text":"never shows","time":20}'
    call snap browser_snapshot '{}'
    call scr browser_scroll '{"direction":"down"}'
    mkdir -p "$WORK/data-browser-agent"; printf '{"browser_agent_js":true,"browser_agent_ask":true,"browser_agent_sites":["localhost"]}\n' > "$WORK/data-browser-agent/settings.json"
    HOOK="$ROOT/target/debug/ternarycode-hook"
    run browser-agent 120 "sleep 1000;; action add-project $P1;; sleep 1500;; keys m() { $HOOK mcp claude < $MCP/\$1.json > $MCP/\$1.out; echo ok-\$1; }; clear\\r;; sleep 300;; keys m nav\\r;; wait-screen ok-nav;; wait-tabs 0:2;; wait-pages 3*;; wait-panel shown;; expect-file $MCP/nav.out Page: Agent Page;; expect-file $MCP/nav.out [ref=e1];; wait-browser Agent Page;; keys m add\\r;; wait-screen ok-add;; expect-file $MCP/add.out Clicked Add one button.;; expect-file $MCP/add.out Count: 1;; keys m typ\\r;; wait-screen ok-typ;; expect-file $MCP/typ.out linen;; keys m con\\r;; wait-screen ok-con;; expect-file $MCP/con.out [log] clicked 1;; keys m js\\r;; wait-screen ok-js;; expect-file $MCP/js.out Agent Page / 1;; keys m pic\\r;; wait-screen ok-pic;; expect-file $MCP/pic.out image/png;; keys m sec\\r;; wait-screen ok-sec;; expect-file $MCP/sec.out Page: Second;; keys m bak\\r;; wait-screen ok-bak;; expect-file $MCP/bak.out Page: Agent Page;; keys m scr\\r;; wait-screen ok-scr;; expect-file $MCP/scr.out Scrolled down.;; hook 2 claude SessionStart;; keys m away &\\r;; wait-shown browser-ask:3;; wait-status needs-input;; expect-web-placed;; shot e2e-browser-ask;; click browser-block:3;; wait-screen ok-away;; wait-status running;; expect-file $MCP/away.out Blocked by the user: example.com;; wait-browser Agent Page;; keys m inv &\\r;; wait-shown browser-ask:3;; click browser-always:3;; wait-screen ok-inv;; expect-file $MCP/inv.out Opened http://127.0.0.1:$WEBPORT/;; expect-file $MCP/inv.out Page: TC Test Page;; keys m inv2\\r;; wait-screen ok-inv2;; expect-file $MCP/inv2.out Opened http://127.0.0.1:$WEBPORT/second.html;; expect-file $MCP/inv2.out Page: Second;; expect-hidden browser-ask:3;; keys clear; m nav\\r;; wait-screen ok-nav;; keys m hold &\\r;; sleep 1000;; wait-shown browser-take-over:3;; shot e2e-browser-agent;; click browser-take-over:3;; sleep 400;; expect-shown browser-take-over:3;; focus-pane 0;; wait-screen ok-hold;; expect-file $MCP/hold.out took the browser over from Claude Code;; keys m snap\\r;; wait-screen ok-snap;; expect-file $MCP/snap.out has the browser now;; click browser-take-over:3;; sleep 300;; keys clear; m snap\\r;; wait-screen ok-snap;; expect-file $MCP/snap.out Page: Agent Page;; quit"
    expect_saved() { grep -q "$2" "$WORK/data-$1/workspace.json" && echo "ok    $1 saved $2" || { echo "FAIL  $1 did not save $2"; FAIL=$((FAIL + 1)); }; }
    [ -z "$ONLY" ] || [[ "browser-agent" == *"$ONLY"* ]] && expect_saved browser-agent '"127\.0\.0\.1"'

    # An agent's click that opens a sign-in pop-up: the pop-up opens tied to the page, the
    # agent hears of it and its next steps act in it; its click there signs the page in and the
    # pop-up closes, after which the steps act in the page again; browser_navigate closes an open
    # pop-up and goes on in the page. A pop-up to a site the agent may not open is asked about
    # first (Block: not opened).
    printf '<!doctype html><title>Agent Popup Opener</title><button onclick="window.open(&quot;/agentsignin.html&quot;, &quot;s&quot;, &quot;width=480,height=560&quot;)">Sign in</button><button onclick="window.open(&quot;http://tc-popup.invalid/x&quot;, &quot;w&quot;, &quot;width=400,height=400&quot;)">Sign in elsewhere</button><script>window.addEventListener("message", function (e) { if (e.origin === location.origin) document.title = "Signed in: " + e.data; });</script>\n' > "$SITE/agentpop.html"
    printf '<!doctype html><title>Agent Sign In</title><button onclick="window.opener.postMessage(&quot;agent-ok&quot;, &quot;*&quot;); window.close();">Continue</button><input type=file onchange="document.title=this.files[0].name">\n' > "$SITE/agentsignin.html"
    printf 'popup fixture\n' > "$P1/popup-upload.txt"
    call pup browser_file_upload '{"ref":"e2","element":"File","paths":["popup-upload.txt"]}'
    call pnav browser_navigate "{\"url\":\"localhost:$WEBPORT/agentpop.html\"}"
    call pclick browser_click '{"ref":"e1","element":"Sign in button"}'
    call pcont browser_click '{"ref":"e1","element":"Continue button"}'
    call pclick2 browser_click '{"ref":"e1","element":"Sign in button"}'
    call pnav2 browser_navigate "{\"url\":\"localhost:$WEBPORT/agentpop.html\"}"
    call pelse browser_click '{"ref":"e2","element":"Sign in elsewhere button"}'
    # The calls run from a preset (no typing: the keyboard is not needed while the user works).
    printf 'm() { "%s" mcp claude < "%s/$1.json" > "%s/$1.out"; echo "ok-$1"; }\nm pnav; m pclick; sleep 3; m pup; m pcont; m pclick2; sleep 2; m pnav2; m pelse\n' "$HOOK" "$MCP" "$MCP" > "$WORK/agentpop.sh"
    mkdir -p "$WORK/data-browser-agent-popup"; printf '{"browser_agent_ask":true,"presets":[{"id":"popper","name":"Popper","command":"sh %s"}]}\n' "$WORK/agentpop.sh" > "$WORK/data-browser-agent-popup/settings.json"
    run browser-agent-popup 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action run popper;; wait-screen ok-pnav;; expect-file $MCP/pnav.out Page: Agent Popup Opener;; wait-screen ok-pclick;; wait-popups 1;; expect-file $MCP/pclick.out A pop-up window opened;; expect-file $MCP/pclick.out Page: Agent Sign In (a pop-up window);; wait-screen ok-pup;; expect-file $MCP/pup.out Page: popup-upload.txt;; wait-screen ok-pcont;; wait-popups 0;; expect-file $MCP/pcont.out The pop-up window closed;; expect-file $MCP/pcont.out Page: Signed in: agent-ok;; wait-pages 3*;; wait-screen ok-pclick2;; wait-popups 1;; wait-screen ok-pnav2;; wait-popups 0;; expect-file $MCP/pnav2.out The pop-up window closed;; expect-file $MCP/pnav2.out Page: Agent Popup Opener;; wait-shown browser-ask:3;; wait-popups 0;; click browser-block:3;; wait-screen ok-pelse;; expect-file $MCP/pelse.out Blocked by the user: tc-popup.invalid;; wait-popups 0;; quit"
    # A page's dialogs show as a bar above it and the page goes on with the answer (Cancel, OK, a
    # prompt's text); a download lands in the downloads folder and is listed on the page. An
    # agent is told of a dialog its click opened, answers it with browser_handle_dialog, and hears
    # where a download went.
    DL="$WORK/downloads"; mkdir -p "$DL"; printf 'hello download\n' > "$SITE/file.txt"
    printf '<!doctype html><title>Dialogs</title><button id="rm" onclick="document.title = confirm(&quot;Remove Wool Beanie?&quot;) ? &quot;Removed&quot; : &quot;Kept&quot;">Remove</button><button id="hi" onclick="alert(&quot;Hello there&quot;); document.title = &quot;Alerted&quot;">Hello</button><button id="nm" onclick="document.title = &quot;Name: &quot; + prompt(&quot;Your name?&quot;, &quot;Dina&quot;)">Name</button><a id="dl" href="/file.txt" download>Get the file</a>\n' > "$SITE/dialogs.html"
    run browser-dialogs 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web http://localhost:$WEBPORT/dialogs.html;; wait-browser Dialogs;; wait-pages 3*;; sleep 800;; web-click document.getElementById('rm');; wait-dialog Remove Wool Beanie;; expect-shown browser-dialog:3;; shot e2e-browser-dialog;; click browser-dialog-cancel:3;; wait-browser Kept;; expect-hidden browser-dialog:3;; web-click document.getElementById('rm');; wait-dialog Remove Wool Beanie;; click browser-dialog-ok:3;; wait-browser Removed;; web-click document.getElementById('hi');; wait-dialog Hello there;; click browser-dialog-ok:3;; wait-browser Alerted;; web-click document.getElementById('nm');; wait-dialog Your name;; click browser-dialog-ok:3;; wait-browser Name: Dina;; web-click document.getElementById('dl');; wait-download file.txt;; expect-file $DL/file.txt hello download;; expect-shown browser-downloads:3;; quit"
    call dnav browser_navigate "{\"url\":\"localhost:$WEBPORT/dialogs.html\"}"
    call drm browser_click '{"ref":"e1","element":"Remove button"}'
    call dno browser_handle_dialog '{"accept":false}'
    call dnm browser_click '{"ref":"e3","element":"Name button"}'
    call dyes browser_handle_dialog '{"accept":true,"promptText":"Ada"}'
    call ddl browser_click '{"ref":"e4","element":"Get the file link"}'
    printf 'm() { "%s" mcp claude < "%s/$1.json" > "%s/$1.out"; echo "ok-$1"; }\nm dnav; m drm; m dno; m dnm; m dyes; m ddl\n' "$HOOK" "$MCP" "$MCP" > "$WORK/agentdlg.sh"
    mkdir -p "$WORK/data-browser-agent-dialogs"; printf '{"presets":[{"id":"dlg","name":"Dialogs","command":"sh %s"}]}\n' "$WORK/agentdlg.sh" > "$WORK/data-browser-agent-dialogs/settings.json"
    # The file the scenario before downloaded goes (a download onto it would fail).
    rm -f "$DL/file.txt"
    run browser-agent-dialogs 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action run dlg;; wait-screen ok-ddl;; expect-file $MCP/drm.out A dialog is open in the page (confirm;; expect-file $MCP/drm.out Remove Wool Beanie?;; expect-file $MCP/dno.out Dismissed the dialog;; expect-file $MCP/dno.out Page: Kept;; expect-file $MCP/dnm.out A dialog is open in the page (prompt;; expect-file $MCP/dyes.out Page: Name: Ada;; expect-file $MCP/ddl.out Downloaded file.txt to $DL/file.txt;; quit"
    # A page's tools: the find bar counts and steps through matches (round), the zoom steps
    # (WebKit draws the page at it; the toolbar's chip shows it and a click resets it), and the
    # Web Inspector opens.
    printf '<!doctype html><title>Find Page</title><p>Linen shirt</p><p>Wool beanie</p><p>linen tote and LINEN scarf</p>\n' > "$SITE/find.html"
    run browser-tools 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web http://localhost:$WEBPORT/find.html;; wait-browser Find Page;; wait-pages 3*;; sleep 800;; page-find linen;; wait-page-find 1/3;; expect-shown browser-find:3;; page-find-next;; wait-page-find 2/3;; page-find-next;; wait-page-find 3/3;; page-find-next;; wait-page-find 1/3;; page-find-prev;; wait-page-find 3/3;; shot e2e-browser-find;; page-find zzz;; wait-page-find 0/0;; page-zoom 1;; sleep 400;; expect-page-zoom 1.1;; expect-shown browser-zoom:3;; page-zoom 1;; sleep 400;; expect-page-zoom 1.25;; click browser-zoom:3;; sleep 400;; expect-page-zoom 1;; expect-hidden browser-zoom:3;; page-inspect;; wait-inspector;; page-print;; sleep 1500;; shot e2e-browser-print;; key esc;; sleep 800;; expect-web-placed;; quit"
    # An agent acting as a person: real keys type and submit, the pointer hovers, drags (pointer
    # events, and the page's own drag and drop), a file field gets a project file (one outside the
    # project and Downloads is refused), and a frame of another site (127.0.0.1 in a localhost
    # page) takes clicks and keys at points of the page.
    printf 'upload me\n' > "$P1/upload.txt"
    printf '<!doctype html><title>Pay Frame</title><body style="margin:0"><input id="card" style="position:absolute;left:10px;top:10px;width:200px;height:30px"><button style="position:absolute;left:10px;top:60px;width:100px;height:30px" onclick="parent.postMessage(&quot;paid:&quot; + document.getElementById(&quot;card&quot;).value, &quot;*&quot;)">Pay</button></body>\n' > "$SITE/frame.html"
    printf '<!doctype html><title>Human Page</title><body style="margin:0;font:14px sans-serif"><form onsubmit="event.preventDefault(); document.title = &quot;Submitted: &quot; + this.q.value"><input name="q" aria-label="Search field" style="position:absolute;left:10px;top:10px;width:150px"><button style="position:absolute;left:170px;top:10px">Search</button></form><div role="button" style="position:absolute;left:10px;top:50px;width:100px;height:30px;background:#ddd" onmouseenter="document.title = &quot;Hovered&quot;">Hover me</div><div id="a" role="button" style="position:absolute;left:10px;top:90px;width:80px;height:30px;background:#cde">Drag A</div><div id="b" role="button" style="position:absolute;left:200px;top:90px;width:80px;height:30px;background:#edc">Target B</div><div role="button" draggable="true" style="position:absolute;left:10px;top:130px;width:80px;height:30px;background:#dec" ondragstart="event.dataTransfer.setData(&quot;text&quot;, &quot;c&quot;)">Card C</div><div role="button" style="position:absolute;left:200px;top:130px;width:80px;height:30px;background:#ced" ondragover="event.preventDefault()" ondrop="document.title = &quot;HTML5 drop &quot; + event.dataTransfer.getData(&quot;text&quot;)">Drop D</div><input type="file" aria-label="Receipt" style="position:absolute;left:10px;top:170px" onchange="document.title = &quot;File: &quot; + this.files[0].name"><iframe title="Pay" src="http://127.0.0.1:%s/frame.html" style="position:absolute;left:20px;top:220px;width:320px;height:120px;border:0"></iframe><script>let down = false; document.getElementById("a").addEventListener("pointerdown", () => down = true); document.addEventListener("pointerup", (e) => { const t = document.elementFromPoint(e.clientX, e.clientY); if (down && t && t.id === "b") document.title = "Dropped on B"; down = false; }); addEventListener("message", (e) => { if (String(e.data).startsWith("paid:")) document.title = "Paid: " + String(e.data).slice(5); });</script></body>\n' "$WEBPORT" > "$SITE/human.html"
    call hnav browser_navigate "{\"url\":\"localhost:$WEBPORT/human.html\"}"
    call hq browser_click '{"ref":"e1","element":"Search field"}'
    call htype browser_keyboard_type '{"text":"hello","submit":true}'
    call hhover browser_hover '{"ref":"e3","element":"Hover me"}'
    call hdrag browser_drag '{"startRef":"e4","startElement":"Drag A","endRef":"e5","endElement":"Target B"}'
    call hdnd browser_drag '{"startRef":"e6","startElement":"Card C","endRef":"e7","endElement":"Drop D"}'
    call hup browser_file_upload '{"ref":"e8","element":"Receipt","paths":["upload.txt"]}'
    call hbad browser_file_upload '{"ref":"e8","element":"Receipt","paths":["/etc/hosts"]}'
    call hshot browser_take_screenshot '{}'
    call hxy1 browser_mouse_click_xy '{"x":130,"y":245,"element":"Card number in the Pay frame"}'
    call htype2 browser_keyboard_type '{"text":"4242"}'
    call hxy2 browser_mouse_click_xy '{"x":80,"y":295,"element":"Pay in the Pay frame"}'
    printf 'm() { "%s" mcp claude < "%s/$1.json" > "%s/$1.out"; echo "ok-$1"; }\nm hnav; m hq; m htype; m hhover; m hdrag; m hdnd; m hup; m hbad; m hshot; m hxy1; m htype2; m hxy2\n' "$HOOK" "$MCP" "$MCP" > "$WORK/agenthuman.sh"
    mkdir -p "$WORK/data-browser-agent-human"; printf '{"presets":[{"id":"hum","name":"Human","command":"sh %s"}]}\n' "$WORK/agenthuman.sh" > "$WORK/data-browser-agent-human/settings.json"
    run browser-agent-human 90 "sleep 1000;; action add-project $P1;; sleep 1500;; action run hum;; wait-screen ok-hdrag;; wait-screen ok-hbad;; wait-screen ok-hxy1;; wait-screen ok-hxy2;; expect-file $MCP/hnav.out [ref=e8];; expect-file $MCP/htype.out Page: Submitted: hello;; expect-file $MCP/hhover.out Page: Hovered;; expect-file $MCP/hdrag.out Page: Dropped on B;; expect-file $MCP/hdnd.out Page: HTML5 drop c;; expect-file $MCP/hup.out Page: File: upload.txt;; expect-file $MCP/hbad.out outside the project;; expect-file $MCP/hshot.out CSS pixels;; expect-file $MCP/hxy2.out Page: Paid: 4242;; window-shot e2e-agent-page;; quit"
    # An agent typing (macOS): keys the page does not take (nothing in it has the keyboard) go
    # nowhere, never into the terminal; text typed into an editor stays in order, though the
    # page got the keyboard back and forth between calls; the user's keys meanwhile go to the
    # terminal, not into the agent's text. Text typed after a click made in an earlier call goes
    # where the click put the caret, even when the user clicks the terminal while it is typed.
    printf '<!doctype html><title>Typing Page</title><body style="margin:0;font:14px sans-serif"><div contenteditable="true" aria-label="Note" style="position:absolute;left:10px;top:10px;width:400px;min-height:40px;border:1px solid #888"></div><div contenteditable="true" aria-label="Greeting" style="position:absolute;left:10px;top:120px;width:600px;border:1px solid #888">Hello world</div><p style="position:absolute;left:10px;top:300px">Nothing here</p>\n' > "$SITE/typing.html"
    call tnav browser_navigate "{\"url\":\"localhost:$WEBPORT/typing.html\"}"
    call tblank browser_mouse_click_xy '{"x":300,"y":200,"element":"empty space"}'
    call tleak browser_keyboard_type "{\"text\":\"echo leaked > $MCP/leak.txt\\n\"}"
    call tenter browser_press_key '{"key":"Enter"}'
    call tnote browser_click '{"ref":"e1","element":"Note"}'
    call tkt browser_keyboard_type '{"text":"The quick brown fox jumps over the lazy dog, then the quick brown fox naps.\nLine two."}'
    call tget browser_evaluate '{"function":"() => document.querySelector(\"[contenteditable]\").innerText"}'
    call tgreet browser_click '{"ref":"e2","element":"Greeting"}'
    call tgkt browser_keyboard_type '{"text":", typed in the next call while the user clicks the terminal."}'
    call tgget browser_evaluate '{"function":"() => document.querySelector(\"[aria-label=Greeting]\").innerText"}'
    mkdir -p "$WORK/data-browser-typing"; printf '{"browser_agent_js":true}\n' > "$WORK/data-browser-typing/settings.json"
    run browser-typing 60 "sleep 1000;; action add-project $P1;; sleep 1500;; keys m() { $HOOK mcp claude < $MCP/\$1.json > $MCP/\$1.out; echo ok-\$1; }; clear\\r;; sleep 300;; keys m tnav\\r;; wait-screen ok-tnav;; wait-browser Typing Page;; keys m tblank\\r;; wait-screen ok-tblank;; keys m tleak\\r;; wait-screen ok-tleak;; keys m tenter\\r;; wait-screen ok-tenter;; sleep 800;; expect-not-file $MCP/leak.txt leaked;; keys m tnote\\r;; wait-screen ok-tnote;; keys m tkt\\r;; sleep 400;; keys qq;; wait-screen qqok-tkt;; clear-line;; keys m tget\\r;; wait-screen ok-tget;; expect-file $MCP/tget.out The quick brown fox jumps over the lazy dog, then the quick brown fox naps.;; expect-file $MCP/tget.out Line two.;; expect-not-file $MCP/tget.out qq;; keys m tgreet\\r;; wait-screen ok-tgreet;; keys m tgkt\\r;; sleep 400;; click pane:2;; wait-screen ok-tgkt;; keys m tgget\\r;; wait-screen ok-tgget;; expect-file $MCP/tgget.out Hello world, typed in the next call while the user clicks the terminal.;; quit"
    # The user's keyboard stays where the user types, whatever pages and agents do (macOS):
    # moved to the terminal by a key (not a click), it leaves the page; an agent types in its
    # page while the user types in the terminal (each key to its own place, ⌘J to the app's
    # menu) and gives the keyboard back after; a click in a page of the user's and keys typed at once go there; a
    # click in the terminal takes the keyboard from that page; the agent's keys wait while the
    # user types in another page, and neither text loses a key; a page that keeps focusing a
    # field of its own does not take the user's keys.
    printf '<!doctype html><title>Iso Page</title><body style="margin:0;font:14px sans-serif"><textarea id="t" aria-label="Notes" style="position:absolute;left:10px;top:10px;width:500px;height:80px"></textarea></body>\n' > "$SITE/iso.html"
    printf '<!doctype html><title>User Page</title><body style="margin:0;font:14px sans-serif"><input id="u" aria-label="User field" style="position:absolute;left:10px;top:10px;width:300px"></body>\n' > "$SITE/user.html"
    printf '<!doctype html><title>Self Page</title><body style="margin:0;font:14px sans-serif"><input id="s" aria-label="Self field" style="position:absolute;left:10px;top:10px;width:300px"><script>setInterval(() => document.getElementById("s").focus(), 150);</script></body>\n' > "$SITE/self.html"
    call inav browser_navigate "{\"url\":\"localhost:$WEBPORT/iso.html\"}"
    call inote browser_click '{"ref":"e1","element":"Notes"}'
    call ikt browser_keyboard_type '{"text":"Typed by the agent, key by key, while the user types in the terminal."}'
    call ikt2 browser_keyboard_type '{"text":" And more."}'
    call iget browser_evaluate '{"function":"() => document.querySelector(\"#t\").value"}'
    call iclk browser_click '{"ref":"e1"}'
    mkdir -p "$WORK/data-browser-isolation"; printf '{"browser_agent_js":true}\n' > "$WORK/data-browser-isolation/settings.json"
    run browser-isolation 120 "sleep 1000;; action add-project $P1;; sleep 1500;; keys m() { $HOOK mcp claude < $MCP/\$1.json > $MCP/\$1.out; echo ok-\$1; }; clear; echo ready-\$((1+1))\\r;; wait-screen ready-2;; keys m inav\\r;; wait-screen ok-inav;; wait-browser Iso Page;; sleep 500;; page-focus;; wait-page-focus;; sleep 300;; expect-page-keyboard yes;; focus-pane 0;; sleep 600;; expect-page-focus no;; expect-page-keyboard no;; keys m inote\\r;; wait-screen ok-inote;; sleep 300;; keys m ikt\\r;; sleep 700;; keys zz;; sleep 200;; key cmd+j;; sleep 200;; keys yy;; window-shot e2e-agent-typing;; wait-screen zzyyok-ikt;; wait-toast No agent is waiting for you;; sleep 600;; expect-page-keyboard no;; expect-page-focus no;; clear-line;; keys echo back-\$((3+4))\\r;; wait-screen back-7;; clear-line;; keys m iclk; m iclk; m iclk\\r;; sleep 250;; keys q;; sleep 120;; keys w;; sleep 120;; keys e;; sleep 120;; keys r;; sleep 120;; keys t;; sleep 120;; keys y;; wait-screen % qwerty;; wait-web document.querySelector('#t').value === 'Typed by the agent, key by key, while the user types in the terminal.' => true;; clear-line;; action open-web http://localhost:$WEBPORT/user.html;; wait-browser User Page;; wait-pages 3,4*;; sleep 800;; web-click document.querySelector('#u');; sleep 150;; keys hello;; wait-web document.querySelector('#u').value => \"hello\";; expect-page-focus front;; expect-looked-at yes;; key cmd+j;; wait-toast No agent is waiting for you;; expect-looked-at yes;; expect-screen-count hello 0;; click pane:2;; sleep 400;; expect-page-focus no;; expect-page-keyboard no;; keys echo in-term-\$((5+6))\\r;; wait-screen in-term-11;; wait-web document.querySelector('#u').value => \"hello\";; keys m ikt2\\r;; sleep 600;; click page-tab:4;; wait-pages 3,4*;; sleep 300;; web-click document.querySelector('#u');; sleep 200;; keys abc;; sleep 200;; keys def;; wait-screen ok-ikt2;; wait-web document.querySelector('#u').value => \"helloabcdef\";; expect-page-focus front;; expect-page-keyboard yes;; click pane:2;; sleep 400;; keys m iget\\r;; wait-screen ok-iget;; expect-file $MCP/iget.out Typed by the agent, key by key, while the user types in the terminal. And more.;; action open-web http://localhost:$WEBPORT/self.html;; wait-browser Self Page;; sleep 800;; click pane:2;; sleep 400;; keys echo self-\$((6+7))\\r;; wait-screen self-13;; wait-web document.querySelector('#s').value => \"\";; expect-page-focus no;; quit"

    # An agent's first browser call after a prompt shows the Browser panel. The user hides it;
    # the agent's next call (no prompt since) leaves it hidden; after the user types into the
    # agent's terminal (a prompt), its next call shows it again.
    call snav browser_navigate "{\"url\":\"localhost:$WEBPORT/agent.html\"}"
    call ssnap browser_snapshot '{}'
    call ssnap2 browser_snapshot '{}'
    call ssnapb browser_snapshot '{}'
    printf 'm() { "%s" mcp claude < "%s/$1.json" > "%s/$1.out"; echo "ok-$1"; }\nm snav\nwhile [ ! -f "%s/go" ]; do sleep 0.2; done\nm ssnap\nwhile [ ! -f "%s/go2" ]; do sleep 0.2; done\nm ssnapb\nread a\nm ssnap2\n' "$HOOK" "$MCP" "$MCP" "$MCP" "$MCP" > "$WORK/agentshow.sh"
    mkdir -p "$WORK/data-browser-agent-show"; printf '{"presets":[{"id":"show","name":"Show","command":"sh %s"}]}\n' "$WORK/agentshow.sh" > "$WORK/data-browser-agent-show/settings.json"
    run browser-agent-show 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action run show;; wait-screen ok-snav;; wait-panel shown;; action show-browser;; wait-panel hidden;; write-file $MCP/go go;; wait-screen ok-ssnap;; sleep 500;; wait-panel hidden;; expect-file $MCP/ssnap.out Page: Agent Page;; keys typed;; sleep 300;; write-file $MCP/go2 go;; wait-screen ok-ssnapb;; sleep 500;; wait-panel hidden;; keys again\\r;; wait-screen ok-ssnap2;; wait-panel shown;; quit"

    # The update dialog (a release from a test feed; Later at launch, then Update in the status
    # bar) covers the page: its web view hides under it (else the page would show over the
    # dialog) and comes back after Later.
    printf '{"tag_name":"v99.0.0","html_url":"https://example.invalid/releases/v99.0.0","published_at":"2026-11-18T00:00:00Z","body":"Test release","assets":[]}\n' > "$WORK/feed.json"
    mkdir -p "$WORK/data-browser-update"; printf '{"check_updates":true}\n' > "$WORK/data-browser-update/settings.json"
    export TERNARYCODE_UPDATE_FEED="file://$WORK/feed.json"
    run browser-update 60 "sleep 1000;; action add-project $P1;; wait-shown update-close;; sleep 500;; key esc;; wait-hidden update-close;; action open-web http://localhost:$WEBPORT/;; wait-browser TC Test Page;; wait-pages 3*;; sleep 500;; expect-web-placed;; click update-button;; wait-shown update-close;; sleep 500;; expect-web-hidden;; shot e2e-browser-update;; click update-close;; wait-hidden update-close;; sleep 500;; expect-web-placed;; quit"
    unset TERNARYCODE_UPDATE_FEED

    # More of the browser: $BROWSER (Python's webbrowser) opens the page beside the terminal; its
    # console's error and warning show as a chip, then in the drawer; under the palette the page
    # is a picture; `open https://…` and `ternarycode browse` go to the same browser; a link to a
    # new window, clicked, opens a tab; a page whose server stops says so, and comes back by
    # itself when it answers again; an agent's own JavaScript is refused unless allowed.
    printf '<!doctype html><title>Console Page</title><h1>Console</h1><script>console.log("hello"); console.warn("slow image"); setTimeout(function () { null.qty; }, 50);</script>\n' > "$SITE/console.html"
    printf '<!doctype html><title>New Window Page</title><a href="/second.html" target="_blank" style="display:block;font:40px sans-serif;padding:30px 20px;height:200px">New window</a>\n' > "$SITE/newwin.html"
    DOWNPORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
    call evl browser_evaluate '{"function":"() => 1"}'
    run browser-more 90 "sleep 1000;; action add-project $P1;; sleep 1500;; keys python3 -c 'import webbrowser; webbrowser.open(\"http://localhost:$WEBPORT/console.html\")'\\r;; wait-browser Console Page;; wait-pages 3*;; sleep 1000;; expect-shown browser-console:3;; click browser-console:3;; sleep 400;; expect-shown browser-console-drawer:3;; sleep 300;; expect-web-placed;; shot e2e-browser-console;; action palette;; sleep 800;; expect-web-hidden;; shot e2e-browser-still;; key esc;; sleep 600;; expect-web-placed;; focus-pane 0;; keys clear; open http://localhost:$WEBPORT/second.html\\r;; wait-browser Second;; keys \"\$(dirname \"\$TERNARYCODE_HOOK\")/ternarycode\" browse http://localhost:$WEBPORT/newwin.html\\r;; wait-browser New Window Page;; sleep 800;; mouse down browser:3@0.3,0.08;; mouse up browser:3@0.3,0.08;; wait-tabs 0:2;; wait-pages 3,4*;; wait-browser Second;; click page-tab:3;; wait-pages 3*,4;; sleep 300;; focus-pane 0;; keys \"\$(dirname \"\$TERNARYCODE_HOOK\")/ternarycode\" browse http://localhost:$DOWNPORT/\\r;; wait-pages 3,5*,4;; sleep 2500;; expect-shown browser-down:5;; shot e2e-browser-down;; keys python3 -m http.server $DOWNPORT --bind 127.0.0.1 &\\r;; sleep 4000;; expect-hidden browser-down:5;; wait-browser Directory listing;; keys kill %1; $HOOK mcp claude < $MCP/evl.json > $MCP/evl.out; echo ok-\$((1+1))-evl\\r;; wait-screen ok-2-evl;; expect-file $MCP/evl.out JavaScript in pages is off;; action settings-browser;; sleep 600;; shot e2e-settings-browser;; key esc;; quit"
    # A page's script can't take the keyboard from a terminal (it says it was clicked every 50
    # ms; anyone's script can post that); a real click on the page gives it the keyboard.
    printf '<!doctype html><title>Focus Page</title><h1 style="height:400px">Grab</h1><script>setInterval(function () { try { window.ipc.postMessage("focus"); } catch (e) {} }, 50);</script>\n' > "$SITE/focus.html"
    run browser-focus 60 "sleep 1000;; action add-project $P1;; sleep 1500;; keys clear; open http://localhost:$WEBPORT/focus.html\\r;; wait-browser Focus Page;; wait-pages 3*;; sleep 1000;; focus-pane 0;; sleep 800;; expect-page-focus no;; keys echo kept-\$((40+2))\\r;; wait-screen kept-42;; expect-page-focus no;; mouse down browser:3@0.5,0.3;; mouse up browser:3@0.5,0.3;; wait-page-focus;; quit"
    # Full screen: each page's own window (browser_host) goes into the window's Space with it,
    # laid over its pane, and the user can type in it there.
    printf '<!doctype html><title>Full Page</title><body style="margin:0"><input id="f" style="position:absolute;left:10px;top:10px;width:200px"></body>\n' > "$SITE/full.html"
    run browser-fullscreen 60 "sleep 1000;; action add-project $P1;; sleep 1500;; keys clear; open http://localhost:$WEBPORT/full.html\\r;; wait-browser Full Page;; wait-pages 3*;; sleep 800;; expect-web-placed;; fullscreen on;; sleep 3000;; expect-web-placed;; web-click document.querySelector('#f');; sleep 200;; keys full;; wait-web document.querySelector('#f').value => \"full\";; expect-looked-at yes;; click pane:2;; sleep 300;; keys echo fs-\$((2+3))\\r;; wait-screen fs-5;; fullscreen off;; sleep 3000;; expect-web-placed;; quit"
    # A sign-in pop-up (window.open with a size, after a click in the page, as "Continue with
    # Google" does) opens in a window of its own, tied to the page: it reports back through
    # window.opener and closes itself, and the page goes on signed in, with no new page in the
    # panel. Its title bar names the site; keys with ⌘ stay in it (⌘A selects its field's text, ⌘←
    # goes to the field's start, ⌘K does not open the palette behind it, ⌘W closes the pop-up, not the pane behind it).
    printf '<!doctype html><title>Popup Opener</title><button id="signin" style="font:30px sans-serif;margin:40px;padding:20px">Sign in</button><button id="stay" style="font:30px sans-serif;margin:40px;padding:20px">Stay</button><script>document.getElementById("signin").onclick = function () { window.open("/signin.html", "signin", "width=480,height=560"); }; document.getElementById("stay").onclick = function () { window.open("/signin.html?stay", "stay", "width=480,height=560"); }; window.addEventListener("message", function (e) { if (e.origin === location.origin) document.title = "Signed in: " + e.data; });</script>\n' > "$SITE/popup.html"
    printf '<!doctype html><title>Sign In Page</title><h1>Sign in</h1><input id="f" autofocus oninput="document.title = &quot;Typed: &quot; + this.value"><script>if (location.search !== "?stay") setTimeout(function () { window.opener.postMessage("tc-ok", "*"); window.close(); }, 1500);</script>\n' > "$SITE/signin.html"
    run browser-popup 60 "sleep 1000;; action add-project $P1;; sleep 1500;; keys clear; open http://localhost:$WEBPORT/popup.html\\r;; wait-browser Popup Opener;; wait-pages 3*;; sleep 1000;; web-click document.getElementById('signin');; wait-popups 1;; wait-popup signin.html;; sleep 400;; popup-shot e2e-popup;; shot e2e-popup-app;; wait-popups 0;; wait-browser Signed in: tc-ok;; wait-pages 3*;; web-click document.getElementById('stay');; wait-popups 1;; wait-popup stay;; wait-popup-title localhost;; sleep 500;; popup-keys hello;; popup-key cmd+a;; popup-keys z;; wait-popup Typed: z;; popup-key cmd+left;; popup-keys X;; wait-popup Typed: Xz;; popup-key cmd+k;; sleep 600;; expect-web-placed;; wait-popups 1;; popup-key cmd+w;; wait-popups 0;; wait-pages 3*;; wait-tabs 0:2;; quit"

    # Browser profiles: logins of their own. who.html shows the cookie and the storage it finds
    # ("?set=X" keeps X, then goes back to the plain address). alpha keeps "a" in Default, then
    # gets a profile of its own (Client Acme), empty, where it keeps "b"; switching back and forth
    # (an action, and the chip's menu) shows each one's. A sign-in pop-up and an agent's page use
    # the page's profile; a worktree its project's; another project follows Global. After a
    # restart alpha is still in Client Acme; Clear empties only it; Delete sends alpha back to
    # Default and its data goes from disk.
    printf '<!doctype html><title>Who</title><body><script>var q = new URLSearchParams(location.search).get("set"); if (q) { document.cookie = "who=" + q + "; path=/; max-age=3600"; localStorage.setItem("who", q); location.replace("/who.html"); } else { var m = document.cookie.match(/(?:^|; )who=([^;]*)/); document.title = "Who: " + (m ? m[1] : "none") + " / " + (localStorage.getItem("who") || "none"); }</script></body>\n' > "$SITE/who.html"
    printf '<!doctype html><title>Popup Who</title><button id="go" style="font:30px sans-serif;margin:40px;padding:20px">Sign in</button><script>document.getElementById("go").onclick = function () { window.open("/whopopup.html", "who", "width=420,height=420"); }; window.addEventListener("message", function (e) { if (e.origin === location.origin) document.title = "Popup saw: " + e.data; });</script>\n' > "$SITE/whopop.html"
    printf '<!doctype html><title>Who Popup</title><script>var m = document.cookie.match(/(?:^|; )who=([^;]*)/); setTimeout(function () { window.opener.postMessage(m ? m[1] : "none", "*"); window.close(); }, 600);</script>\n' > "$SITE/whopopup.html"
    call pnav browser_navigate "{\"url\":\"localhost:$WEBPORT/who.html\"}"
    PR="$WORK/profrepo"; mkdir -p "$PR"; (cd "$PR" && git init -q -b main && printf 'x\n' > x.txt && git add -A && git -c user.name=t -c user.email=t@t commit -qm init)
    W1="http://localhost:$WEBPORT"
    # Hover hints stay above WebKit. Opening a menu covers the page until Escape.
    run browser-toolbar 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web $W1/who.html;; wait-pages 3*;; wait-browser Who:;; wait-shown browser-profile:3;; mouse move browser-profile:3;; wait-shown browser-toolbar-tip;; sleep 250;; expect-above browser-toolbar-tip browser-profile:3;; expect-web-placed;; shot toolbar-tip;; click browser-profile:3;; sleep 120;; expect-web-hidden;; sleep 300;; shot toolbar-menu;; key esc;; sleep 450;; expect-web-placed;; mouse move browser-pick:3;; sleep 1100;; expect-above browser-toolbar-tip browser-pick:3;; quit"
    run browser-profiles 240 "sleep 1000;; action add-project $P1;; sleep 1500;; sleep 800;; expect-web-profiles 0 0;; action open-web $W1/who.html?set=a;; wait-pages 3*;; wait-browser Who: a / a;; wait-store default;; expect-shown browser-profile:3;; click browser-profile:3;; sleep 400;; shot e2e-profile-default;; key esc;; sleep 300;; action web-profile-new Client Acme;; wait-toast pages use Client Acme now;; wait-store Client Acme;; wait-browser Who: none / none;; sleep 400;; expect-shown browser-profile:3;; expect-web-profiles 1 0;; click browser-address:3;; sleep 200;; key cmd+a;; keys localhost:$WEBPORT/who.html?set=b\\r;; wait-browser Who: b / b;; action web-profile-use default;; wait-store default;; wait-browser Who: a / a;; click browser-profile:3;; sleep 500;; shot e2e-profile-menu;; click-web-profile Client Acme;; wait-store Client Acme;; wait-browser Who: b / b;; click browser-address:3;; sleep 200;; key cmd+a;; keys localhost:$WEBPORT/whopop.html\\r;; wait-browser Popup Who;; sleep 600;; web-click document.getElementById('go');; wait-browser Popup saw: b;; wait-popups 0;; focus-pane 0;; keys m() { $HOOK mcp claude < $MCP/\$1.json > $MCP/\$1.out; echo ok-\$1; }; clear; echo ready-\$((1+1))\\r;; wait-screen ready-2;; keys m pnav\\r;; wait-screen ok-pnav;; expect-file $MCP/pnav.out Who: b / b;; action add-project $P2;; sleep 1500;; expect-project beta;; action open-web $W1/who.html;; wait-browser Who: a / a;; wait-store default;; action web-profile-global Client Acme;; wait-store Client Acme;; wait-browser Who: b / b;; action web-profile-use default;; wait-store default;; wait-browser Who: a / a;; action web-profile-use global;; wait-store Client Acme;; action web-profile-global default;; wait-store default;; action add-project $PR;; sleep 1500;; expect-project profrepo;; action web-profile-use Client Acme;; action worktree none pfwt main;; wait-project pfwt;; sleep 800;; action open-web $W1/who.html;; wait-store Client Acme;; wait-browser Who: b / b;; action select-name alpha;; sleep 800;; wait-store Client Acme;; save-web-profile-id Client Acme $WORK/acme-id.txt;; action web-profiles;; sleep 800;; shot e2e-settings-profiles;; key esc;; sleep 300;; quit"
    if selected browser-profiles-2; then mkdir -p "$WORK/data-browser-profiles-2"; cp "$WORK/data-browser-profiles/workspace.json" "$WORK/data-browser-profiles/settings.json" "$WORK/data-browser-profiles-2/" || exit 1; fi
    run browser-profiles-2 150 "sleep 2000;; expect-web-profiles 1 0;; action select-name alpha;; sleep 1000;; wait-pages 3*;; wait-store Client Acme;; wait-browser Who: b / b;; expect-shown browser-profile:3;; action web-profile-clear Client Acme;; sleep 1500;; action browser-reload;; wait-browser Who: none / none;; action web-profile-use default;; wait-store default;; wait-browser Who: a / a;; action web-profile-use Client Acme;; wait-store Client Acme;; wait-browser Who: none / none;; action web-profile-ask-delete Client Acme;; sleep 600;; expect-dialog open;; shot e2e-profile-delete;; click dialog-ok;; sleep 600;; wait-store default;; wait-browser Who: a / a;; expect-web-profiles 0 1;; wait-doomed 0;; expect-shown browser-profile:3;; action web-profile-dialog;; sleep 600;; expect-dialog open;; keys Side Project;; shot e2e-profile-new;; click dialog-ok;; sleep 600;; wait-store Side Project;; wait-browser Who: none / none;; expect-web-profiles 1 0;; action web-profile-delete Side Project;; wait-store default;; wait-doomed 0;; expect-web-profiles 0 0;; quit"
    # Where profiles can't be had (macOS 12 and 13): no chip, no Use Another Account, Settings
    # offers Clear only; a profile in the settings file is not used.
    mkdir -p "$WORK/data-browser-profiles-old"; printf '{"web_profiles":[{"id":"0123456789abcdef4123456789abcdef","name":"Old","color":2}],"web_profile":"0123456789abcdef4123456789abcdef"}\n' > "$WORK/data-browser-profiles-old/settings.json"
    export TERNARYCODE_NO_WEB_PROFILES=1
    run browser-profiles-old 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web $W1/who.html;; wait-pages 3*;; wait-store default;; wait-browser Who: a / a;; expect-hidden browser-profile:3;; action web-profiles;; sleep 800;; shot e2e-settings-profiles-old;; key esc;; sleep 300;; quit"
    unset TERNARYCODE_NO_WEB_PROFILES
    # The Browser toggle in the project bar: with a dev server announced, it opens the page in the
    # Browser panel beside the terminal; ⌘L gives its address field what is typed; ⌘R reloads the
    # page; the panel stays in another tab of the project; the button hides it and shows it again;
    # ⌘L in a project with no page opens one, its address field taking the keyboard.
    run browser-button 60 "sleep 1000;; action add-project $P1;; sleep 1500;; expect-shown panel-toggle:Browser;; keys $WORK/bin/announce $WEBPORT\\r;; wait-shown server-chip;; click panel-toggle:Browser;; wait-tabs 0:2;; wait-pages 3*;; wait-browser TC Test Page;; sleep 500;; expect-web-placed;; shot e2e-browser-button;; action browser-address;; sleep 300;; keys localhost:$WEBPORT/second.html\\r;; wait-browser Second;; action browser-reload;; sleep 800;; wait-browser Second;; action new-tab;; sleep 800;; wait-tabs 0:2 1:4;; wait-panel shown;; sleep 300;; expect-web-placed;; click panel-toggle:Browser;; wait-panel hidden;; sleep 400;; expect-web-hidden;; click panel-toggle:Browser;; wait-panel shown;; sleep 500;; expect-web-placed;; wait-browser Second;; action add-project $P2;; sleep 1500;; action browser-address;; sleep 500;; keys localhost:$WEBPORT\\r;; wait-browser TC Test Page;; quit"
    # Splits are resized by their dividers; the Browser panel by its edge, which takes the drag
    # along both its sides (the terminal's and the page's), also when the pointer then crosses
    # the page. The web view follows each time. Switching to Files hides the Browser, toggling
    # Files again closes the right panel, and Show Browser brings the page back. (The edge's strip
    # is 10 points wide and a drag is told in strips: 13 to the left, then 21 to the right.)
    D_DRAG='mouse down divider:0@0.5,0.5;; sleep 100;; mouse drag divider:0@'
    D_UP=',0.5;; sleep 150;; mouse up divider:0@0.5,0.5;; sleep 600'
    E_DRAG='mouse down panel-edge@0.5,0.5;; sleep 100;; mouse drag panel-edge@'
    E_UP=',0.5;; sleep 150;; mouse up panel-edge@0.5,0.5;; sleep 600'
    run split-resize 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action split-right;; sleep 1000;; wait-tabs 0:2,3;; ${D_DRAG}-20${D_UP};; expect-width pane:3 650 760;; action close-pane;; sleep 800;; action open-web http://localhost:$WEBPORT/;; wait-browser TC Test Page;; wait-pages 4*;; wait-panel shown;; sleep 800;; expect-width browser:4 480 500;; ${E_DRAG}-13${E_UP};; expect-width browser:4 610 645;; expect-web-placed;; ${E_DRAG}21${E_UP};; expect-width browser:4 405 440;; expect-web-placed;; action editor;; sleep 800;; wait-panel hidden;; expect-web-hidden;; action editor;; sleep 600;; expect-hidden panel;; expect-web-hidden;; action show-browser;; sleep 800;; wait-panel shown;; expect-web-placed;; shot e2e-split-resize;; quit"
    # Two agents in one tab, side by side (the case the panel is for): each gets its own page in
    # the one panel; the terminals show stacked beside it (and say so once), side by side again
    # when it hides; the page in front follows the terminal picked, a page tab too; the panel
    # fills the window and Esc puts it back; with four terminals it stays beside them, stacked.
    run browser-panel 90 "sleep 1000;; action add-project $P1;; sleep 1500;; action split-right;; sleep 1000;; wait-tabs 0:2,3;; focus-pane 0;; sleep 300;; keys $HOOK mcp claude < $MCP/nav.json > $MCP/pa.out; echo ok-\$((1+1))a\\r;; wait-screen ok-2a;; wait-pages 4*;; wait-panel stacked;; wait-toast Terminals stacked;; expect-width pane:2 440 620;; expect-width pane:3 440 620;; sleep 500;; expect-web-placed;; shot e2e-browser-panel;; focus-pane 1;; sleep 300;; keys $HOOK mcp claude < $MCP/nav.json > $MCP/pb.out; echo ok-\$((1+1))b\\r;; wait-screen ok-2b;; wait-pages 4,5*;; focus-pane 0;; wait-pages 4*,5;; focus-pane 1;; wait-pages 4,5*;; click page-tab:4;; wait-pages 4*,5;; sleep 400;; expect-web-placed;; click panel-expand;; wait-panel max;; sleep 400;; expect-web-placed;; key esc;; wait-panel stacked;; click panel-close;; wait-panel hidden;; sleep 400;; expect-web-hidden;; expect-width pane:2 420 530;; action show-browser;; wait-panel stacked;; action split-down;; sleep 800;; action split-down;; sleep 800;; wait-panel stacked;; sleep 500;; expect-web-placed;; shot e2e-browser-four;; click page-close:4;; wait-pages 5*;; quit"
    # OpenCode gets the browser tools in every pane: its inline config names the server and the
    # guide file, written in the app's data folder.
    run opencode-env 40 "sleep 1000;; action add-project $P1;; sleep 1500;; keys python3 -c 'import json,os; c=json.loads(os.environ[\"OPENCODE_CONFIG_CONTENT\"]); print(\"oc-\"+c[\"mcp\"][\"ternarycode\"][\"command\"][2]+\"-\"+str(os.path.exists(c[\"instructions\"][-1])))'\\r;; wait-screen oc-opencode-True;; quit"
    # A workspace of an older version, its pages in tabs: they move to the project's panel (the
    # page's own tab goes), shown since one was in the tab in view; saved so from then on.
    mkdir -p "$WORK/data-browser-migrate"
    printf '{"version":1,"projects":[{"id":1,"name":"alpha","path":"%s","color":0,"tabs":[{"layout":{"split":{"dir":"horizontal","ratio":0.5,"a":{"pane":2},"b":{"pane":3}}},"focused":3},{"layout":{"pane":4},"focused":4}],"active_tab":0,"panes":[{"id":2,"cwd":"%s"},{"id":3,"browser":"http://localhost:%s/second.html"},{"id":4,"browser":"http://localhost:%s/"}]}],"active":1,"next_id":5}\n' "$P1" "$P1" "$WEBPORT" "$WEBPORT" > "$WORK/data-browser-migrate/workspace.json"
    run browser-migrate 40 "sleep 2000;; expect-project alpha;; wait-tabs 0:2;; wait-pages 3,4*;; wait-panel shown;; wait-browser TC Test Page;; sleep 500;; expect-web-placed;; click page-tab:3;; wait-browser Second;; quit"
    [ -z "$ONLY" ] || [[ "browser-migrate" == *"$ONLY"* ]] && expect_saved browser-migrate browser_panel
    kill "$WEB_PID" 2>/dev/null
fi

run foreground 40 "sleep 1000;; action add-project $P1;; sleep 1200;; action split-right;; sleep 1000;; focus-pane 0;; sleep 500;; keys sleep 30\\r;; wait-status running;; key ctrl+c;; sleep 500;; wait-status idle;; quit"

run hidden 40 "sleep 1000;; action add-project $P1;; sleep 1000;; action add-project $P2;; sleep 1000;; close-window;; sleep 1500;; expect-alive 2;; hook 2 claude Notification permission_prompt;; sleep 800;; wait-queue 1;; quit"

run quit-restore-1 40 "sleep 1000;; action add-project $P1;; sleep 1200;; hook 2 claude SessionStart;; sleep 500;; keys sleep 300\\r;; sleep 1200;; action quit;; sleep 500;; expect-dialog open;; click dialog-ok;; sleep 3000" no-done
if selected quit-restore-2; then mkdir -p "$WORK/data-quit-restore-2"; cp "$WORK/data-quit-restore-1/workspace.json" "$WORK/data-quit-restore-2/" || exit 1; fi
TERNARYCODE_DEV_CHAT_BIN="$WORK/native" run quit-restore-2 40 "sleep 2000;; expect-project alpha;; wait-pane-mode chat;; wait-chat-ready;; expect-hidden resume:2;; expect-view focus;; quit"

G="$WORK/lazy6"; for i in 1 2 3 4 5 6; do mkdir -p "$G/g$i"; done
run lazy-1 50 "sleep 1000;; action add-project $G/g1;; sleep 700;; action add-project $G/g2;; sleep 700;; action add-project $G/g3;; sleep 700;; action add-project $G/g4;; sleep 700;; action add-project $G/g5;; sleep 700;; action add-project $G/g6;; sleep 1200;; expect-started 6;; sleep 800;; quit"
if selected lazy-2; then mkdir -p "$WORK/data-lazy-2"; cp "$WORK/data-lazy-1/workspace.json" "$WORK/data-lazy-2/" || exit 1; fi
run lazy-2 40 "sleep 2500;; expect-started 1;; action select-name g1;; sleep 1000;; expect-started 2;; quit"

# Documents in the editor: a PDF renders its pages, a CSV and a Word file read into a table and
# text, a picture shows; a CSV can be edited as text.
DOCS="$WORK/docs"; mkdir -p "$DOCS"
cp "$ROOT/tests/quarter.xls" "$DOCS/"
printf 'name,qty,code\nalpha,3,007\nbeta,4.5,\n' > "$DOCS/data.csv"
python3 - "$DOCS" <<'PY'
import sys, zipfile
d = sys.argv[1]
res = "/Resources << /Font << /F1 6 0 R >> >>"
objs = ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 5 0 R %s >>" % res,
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 792 612] /Contents 5 0 R %s >>" % res]
body = b"0 0 1 rg 100 100 200 200 re f 0 0 0 rg BT /F1 24 Tf 72 500 Td (Quarterly Report) Tj ET"
objs.append("<< /Length %d >>\nstream\n%s\nendstream" % (len(body), body.decode()))
objs.append("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>")
out, offs = b"%PDF-1.4\n", []
for i, o in enumerate(objs):
    offs.append(len(out)); out += ("%d 0 obj\n%s\nendobj\n" % (i + 1, o)).encode()
x = len(out)
out += ("xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1)).encode()
out += b"".join(("%010d 00000 n \n" % o).encode() for o in offs)
out += ("trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objs) + 1, x)).encode()
open(d + "/report.pdf", "wb").write(out)
w = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
with zipfile.ZipFile(d + "/notes.docx", "w") as z:
    z.writestr("word/document.xml", '<w:document %s><w:body><w:p><w:r><w:t>Hello docs</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>' % w)
import struct, zlib
def chunk(t, data):
    return struct.pack(">I", len(data)) + t + data + struct.pack(">I", zlib.crc32(t + data) & 0xffffffff)
raw = b"\x00" + b"\xff\x00\x00\xff" * 2
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 1, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")
open(d + "/dot.png", "wb").write(png)
open(d + "/export.xls", "w").write("<table><tr><th>Code</th><th>Total</th></tr><tr><td>121</td><td>305</td></tr></table>")
open(d + "/windows.xls", "w", encoding="utf-16").write("city\tcountry\nJakarta\tIndonesia\n")
open(d + "/notes.rtf", "w").write(r"{\rtf1\ansi Welcome\par Hello}")
open(d + "/build.ps1", "w", encoding="utf-16").write("Write-Output 123")
for kind in ["odt", "odp"]:
    with zipfile.ZipFile(d + "/sample." + kind, "w") as z:
        z.writestr("content.xml", "<office:document-content><office:body><draw:page><text:p>Hello world</text:p></draw:page></office:body></office:document-content>")
with zipfile.ZipFile(d + "/project.zip", "w") as z:
    z.writestr("src/index.ts", "export default true")
PY
# Check the actual painted page bounds, not just the fit toggle.
pdf_fit="sleep 1000;; action add-project $DOCS;; sleep 1200;; open-file $DOCS/report.pdf;; wait-doc kind=pdf state=ready pages=2 rendered>0;; click doc-fit-page;; wait-doc fit=page page=1;; click doc-fit-page;; wait-doc fit=page page=1;; wait-shown doc-whole-page;; sleep 400;; shot fit-portrait;; click doc-next;; wait-doc page=2;; wait-shown doc-whole-page;; sleep 400;; shot fit-landscape;; click doc-fit-width;; wait-doc fit=width page=2;; click zoom-reset;; wait-doc fit=manual zoom=100 page=2;; click zoom-in;; wait-doc zoom=110 page=2;; click doc-fit-page;; wait-doc fit=page page=2;; wait-shown doc-whole-page"
run doc-fit-pdf 60 "$pdf_fit;; quit"
mkdir -p "$WORK/data-doc-fit-narrow"
printf '{"window":[20,50,800,620],"sidebar_width":410,"theme":"light"}' > "$WORK/data-doc-fit-narrow/settings.json"
run doc-fit-narrow 60 "$pdf_fit;; expect-shown doc-stacked;; quit"
run doc-fit-office 60 "sleep 1000;; action add-project $DOCS;; sleep 1200;; open-file $DOCS/sample.odp;; wait-doc kind=slides state=ready;; click doc-fit-page;; wait-doc fit=page;; shot fit-slide;; open-file $DOCS/notes.docx;; wait-doc kind=word state=ready;; click doc-fit-width;; wait-doc fit=width;; click zoom-in;; wait-doc fit=manual zoom=110;; open-file $DOCS/project.zip;; wait-doc kind=archive state=ready;; click doc-fit-width;; wait-doc fit=width;; open-file $DOCS/data.csv;; wait-doc kind=csv state=ready;; click doc-fit-width;; wait-doc fit=width;; shot fit-columns;; open-file $DOCS/quarter.xls;; wait-doc sheets=2;; click doc-fit-width;; wait-doc fit=width;; open-file $DOCS/dot.png;; wait-doc pictures=1;; click doc-actual;; wait-doc fit=manual zoom=100;; click doc-fit-page;; wait-doc fit=page;; quit"
printf '{"price":[1,2,3]}' > "$DOCS/example.json"
run doc-fit-reader 55 "sleep 1000;; action add-project $DOCS;; sleep 1200;; open-file $DOCS/example.json;; wait-active example.json;; wait-shown zoom-pct:100;; click zoom-in;; wait-shown zoom-pct:110;; click editor-preview;; wait-shown reader-row:2;; click zoom-in;; wait-shown zoom-pct:110;; click zoom-in;; wait-shown zoom-pct:125;; shot fit-reader;; click reader-close;; wait-shown zoom-pct:110;; click zoom-reset;; wait-shown zoom-pct:100;; quit"
run doc-legacy 65 "sleep 1000;; action add-project $DOCS;; sleep 1200;; open-file $DOCS/quarter.xls;; wait-doc kind=sheet state=ready sheets=2 rows=2 cols=2;; shot e2e-legacy-excel;; open-file $DOCS/export.xls;; wait-doc sheets=1 rows=2 cols=2;; open-file $DOCS/windows.xls;; wait-doc kind=sheet state=ready rows=2 cols=2;; open-file $DOCS/notes.rtf;; wait-doc kind=word state=ready blocks>0;; open-file $DOCS/sample.odp;; wait-doc kind=slides state=ready slides=1;; open-file $DOCS/sample.odt;; wait-doc kind=word state=ready blocks=1;; open-file $DOCS/project.zip;; wait-doc kind=archive state=ready blocks=1;; open-file $DOCS/build.ps1;; wait-editor Write-Output 123;; quit"
run docs 60 "sleep 1000;; action add-project $DOCS;; sleep 1200;; open-file $DOCS/report.pdf;; wait-doc kind=pdf state=ready pages=2;; wait-doc rendered>0;; shot e2e-doc-pdf;; open-file $DOCS/data.csv;; wait-doc kind=csv state=ready rows=3 cols=3;; open-file $DOCS/notes.docx;; wait-doc kind=word state=ready blocks=2;; open-file $DOCS/dot.png;; wait-doc kind=image pictures=1;; open-file $DOCS/data.csv;; wait-doc rows=3;; quit"
# ⌘F in a document (after a click in it took the keyboard from the terminal): a PDF's text on
# both pages, then Enter to the second; a sheet's cell (selected); a Word file's words.
run doc-find 60 "sleep 1000;; action add-project $DOCS;; sleep 1200;; open-file $DOCS/report.pdf;; wait-doc kind=pdf state=ready pages=2;; click doc-body;; sleep 200;; action find;; sleep 300;; keys quarterly;; wait-doc matches=2 current=1;; key enter;; wait-doc current=2 page=2;; wait-shown doc-visible-match;; shot e2e-doc-find-pdf;; key esc;; sleep 300;; expect-hidden doc-find;; open-file $DOCS/data.csv;; wait-doc kind=csv state=ready;; click doc-body;; action find;; sleep 300;; keys beta;; wait-doc matches=1 cell=2,0;; key esc;; open-file $DOCS/notes.docx;; wait-doc kind=word state=ready;; click doc-body;; action find;; sleep 300;; keys docs;; wait-doc matches=1 current=1;; shot e2e-doc-find-word;; quit"

# The sidebar's Active group: a program running in beta for 2 s moves it under Active, above
# alpha, and ⌘1 follows; once it stops and the linger expires, beta returns to Idle and
# Move Up / Move Down reorders within the group (Active lingers 0.6 s here, 30 s normally).
export TERNARYCODE_ACTIVE_LINGER_MS=600
# Multiple matches open a list. Single matches reveal the session even in a folded group.
activity="sleep 900;; action add-project $P1;; sleep 1100;; action add-project $P2;; sleep 1100;; hook 2 claude UserPromptSubmit - Review alpha;; hook 4 claude UserPromptSubmit - Review beta;; wait-shown sidebar-activity:running;; click sidebar-activity:running;; wait-shown sidebar-result:4;; click sidebar-result:2;; wait-project alpha;; wait-hidden sidebar-result:4"
activity="$activity;; hook 4 claude Stop - Finished beta;; wait-shown sidebar-activity:unread;; expect-above project:alpha project:beta;; click sidebar-group:active;; wait-hidden project:beta;; click sidebar-activity:unread;; wait-project beta;; wait-shown session-pane:4;; wait-hidden sidebar-activity:unread"
run sidebar-activity 45 "$activity;; hook 2 claude PermissionRequest;; wait-shown sidebar-activity:waiting;; click sidebar-activity:waiting;; wait-project alpha;; wait-queue 1;; shot e2e-sidebar-activity;; quit"

run sidebar-order 60 "sleep 1000;; action add-project $P1;; sleep 1000;; action add-project $P2;; sleep 1200;; expect-above project:alpha project:beta;; expect-project beta;; key cmd+alt+up;; sleep 600;; expect-above project:beta project:alpha;; action select 0;; sleep 400;; expect-project beta;; keys sleep 5\\r;; sleep 3000;; expect-shown sidebar-group:active;; expect-shown sidebar-group:idle;; expect-above project:beta project:alpha;; key ctrl+c;; sleep 1000;; expect-hidden sidebar-group:active;; action select 1;; sleep 400;; expect-project alpha;; action move-up;; sleep 400;; expect-above project:alpha project:beta;; shot e2e-sidebar-order;; quit"
unset TERNARYCODE_ACTIVE_LINGER_MS

# The sidebar keeps the width it is dragged to (it used to shrink back to its narrowest).
run sidebar-resize 40 "sleep 1000;; action add-project $P1;; sleep 1200;; expect-width sidebar 240 256;; mouse down sidebar@1.0,0.5;; sleep 100;; mouse drag sidebar@1.4,0.5;; sleep 150;; mouse up sidebar@1.0,0.5;; sleep 1500;; expect-width sidebar 335 360;; sleep 1500;; expect-width sidebar 335 360;; quit"

# A zsh prompt survives resizes whole (v1.2): split, close the split, open and close the editor;
# the screen keeps one prompt per command and no piece of an old one (shell integration marks
# the prompt, the resize clears it before the reflow, zsh redraws it).
run prompt-resize 60 "sleep 1000;; action add-project $P1;; sleep 1500;; keys echo hi\\r;; wait-screen hi;; sleep 600;; action split-right;; sleep 1500;; action close-pane;; sleep 1500;; action editor;; sleep 1500;; action editor;; sleep 1500;; expect-screen-count alpha % 2;; expect-no-line %;; shot e2e-prompt-resize;; quit"

# The editor's language features (v1.3), with a language server answering from plain text.
# Opening a file starts no server (servers on demand): go to definition starts it and runs once
# it is ready. Then: definition (another file) and back, references, diagnostics, completion, rename across
# files (on disk) and its undo, a code action, formatting.
L="$WORK/lsp"; mkdir -p "$L/src"
printf 'fn main() {\n    let x = helper(1);\n    println!("{x}");\n}\n' > "$L/src/main.rs"
printf 'pub fn helper(a: i32) -> i32 {\n    a + 1\n}\n\n// BUG here\n' > "$L/src/util.rs"
run lsp 90 "sleep 1000;; action add-project $L;; sleep 1200;; open-file $L/src/main.rs;; sleep 800;; expect-no-lsp;; goto $L/src/main.rs 1 14;; sleep 400;; action ide def;; wait-active util.rs;; wait-caret 1;; wait-diag 1 0;; action ide back;; wait-active main.rs;; wait-caret 2;; action ide refs;; wait-locations 2;; key esc;; sleep 300;; action ide rename;; wait-rename;; sleep 300;; keys helper2\\r;; sleep 1200;; expect-file $L/src/util.rs fn helper2(;; expect-file $L/src/main.rs helper2(1);; action ide undo;; sleep 800;; expect-file $L/src/util.rs fn helper(;; expect-file $L/src/main.rs helper(1);; goto $L/src/main.rs 2 4;; sleep 400;; keys al;; wait-completion;; key enter;; wait-editor alpha_item;; action ide actions;; sleep 600;; action ide run-action;; wait-editor // TODO;; shot e2e-lsp;; quit"
# Typing while the server works on a rename: its answer is for the old text, so nothing is
# applied (the file not open in the editor keeps its name on disk too).
S="$WORK/lsp-stale"; mkdir -p "$S/src"
printf 'fn main() {\n    let x = helper(1);\n    println!("{x}");\n}\n' > "$S/src/main.rs"
printf 'pub fn helper(a: i32) -> i32 {\n    a + 1\n}\n' > "$S/src/util.rs"
TC_FAKE_LSP_DELAY_MS=1500 run lsp-stale 60 "sleep 1000;; action add-project $S;; sleep 1200;; open-file $S/src/main.rs;; goto $S/src/main.rs 1 14;; sleep 400;; action ide rename;; wait-lsp ready;; wait-rename;; sleep 300;; keys helper2\\r;; sleep 300;; keys zz;; wait-editor zz;; wait-toast nothing was applied|tidak ada yang diterapkan;; expect-file $S/src/util.rs fn helper(;; expect-not-file $S/src/util.rs helper2;; quit"
# ⌘-click on a symbol goes to its definition (starting the server: hovering alone starts none);
# After Back the pointer is still on the old caret. A jump pauses hover until
# the pointer moves, so leave the symbol before returning to it.
run lsp-click 60 "sleep 1000;; action add-project $L;; sleep 1200;; open-file $L/src/main.rs;; goto $L/src/main.rs 1 14;; sleep 500;; mouse move editor-caret;; sleep 1200;; expect-no-lsp;; mouse cmd-move editor-caret;; sleep 200;; mouse cmd-down editor-caret;; mouse cmd-up editor-caret;; wait-active util.rs;; wait-caret 1;; action ide back;; wait-active main.rs;; goto $L/src/main.rs 1 14;; sleep 500;; mouse move stage;; sleep 150;; mouse move editor-caret;; wait-hover;; shot e2e-lsp-click;; quit"
# Without the server installed: the status line says so, with how to install it.
LSP=/nonexistent/tc-no-lsp run lsp-missing 40 "sleep 1000;; action add-project $L;; sleep 1200;; open-file $L/src/util.rs;; action ide def;; wait-lsp missing;; expect-rect ide-status;; quit"


run editor 60 "sleep 1000;; action add-project $P1;; sleep 1200;; open-file $P1/notes.txt;; sleep 800;; write-file $P1/notes.txt notes v2 by agent\\n;; wait-editor v2 by agent;; open-file $P1/src/main.rs:2;; sleep 800;; click editor-text;; sleep 300;; key cmd+down;; keys // mine\\r;; wait-editor // mine;; write-file $P1/src/main.rs fn main() { agent(); }\\n;; wait-conflict;; expect-not-file $P1/src/main.rs // mine;; action force-save;; sleep 500;; expect-file $P1/src/main.rs // mine;; quit"

# The Code drawer's Files column (v1.1, in the drawer since v0.2 of the design): click a file → the editor shows it; files an agent adds or
# changes appear (and get their git letter) without a refresh; nothing is read per frame.
# Review follows the project in view: picking another project while Review is open shows that
# project's changes; picking the first again shows its own.
FA="$WORK/follow-a"; FB="$WORK/follow-b"
for d in "$FA" "$FB"; do mkdir -p "$d" && (cd "$d" && git init -q -b main && printf 'x\n' > keep.txt && git add -A && git -c user.name=t -c user.email=t@t commit -qm init); done
printf 'a\n' > "$FA/only-a.txt"; printf 'b\n' > "$FB/only-b.txt"
run review-follow 60 "sleep 1000;; action add-project $FA;; sleep 1000;; action add-project $FB;; sleep 1000;; action select-name follow-a;; sleep 600;; action review;; wait-review Added:only-a.txt;; action select-name follow-b;; wait-review Added:only-b.txt;; expect-project follow-b;; action select-name follow-a;; wait-review Added:only-a.txt;; quit"

T="$WORK/tree"; mkdir -p "$T/src"
(cd "$T" && git init -q -b main && printf 'line 1\n' > edit.txt && printf 'fn main() {}\n' > src/main.rs \
    && git add -A && git -c user.name=t -c user.email=t@t commit -qm init)
run explorer 60 "sleep 1000;; action add-project $T;; sleep 1500;; action editor;; sleep 600;; wait-tree edit.txt;; expect-shown tree:edit.txt;; action files;; sleep 400;; expect-hidden tree:edit.txt;; action files;; sleep 400;; expect-shown tree:edit.txt;; click tree:edit.txt;; wait-open edit.txt;; expect-rect editor-text;; write-file $T/edit.txt line 1 changed by agent\\n;; wait-git edit.txt M;; write-file $T/added.txt new\\n;; wait-tree added.txt;; wait-git added.txt U;; click panel-close;; sleep 400;; expect-hidden panel;; click panel-toggle:Files;; wait-open edit.txt;; shot e2e-explorer;; quit"

# Resizable file-tree column + multi-file drag-block selection + Files header Changes info pill & jump-to-Changes button.
FP="$WORK/files-polish"; mkdir -p "$FP/src"
(cd "$FP" && git init -q -b main && printf 'line 1\n' > edit.txt && printf 'fn main() {}\n' > src/main.rs \
    && git add -A && git -c user.name=t -c user.email=t@t commit -qm init)
run files-panel-polish 60 "sleep 1000;; action add-project $FP;; sleep 1500;; write-file $FP/edit.txt line 1 changed for header\\n;; write-file $FP/new_feature.txt hello\\n;; write-file $FP/notes_extra.txt extra\\n;; sleep 1200;; action editor;; sleep 600;; wait-tree edit.txt;; expect-shown panel-edge;; expect-hidden files-head-changes;; mouse down panel-edge;; sleep 100;; mouse drag panel-edge@0.5,0.5;; sleep 100;; mouse drag stage@0.82,0.5;; sleep 150;; mouse up stage@0.82,0.5;; sleep 400;; shot e2e-files-panel-resized;; mouse down tree:edit.txt@0.4,0.5;; sleep 100;; mouse drag tree:new_feature.txt@0.4,0.5;; sleep 100;; mouse drag tree:notes_extra.txt@0.4,0.5;; sleep 150;; mouse up tree:notes_extra.txt@0.4,0.5;; sleep 300;; expect-shown files-multi-count;; shot e2e-files-multi-select;; click files-multi-count;; sleep 300;; expect-hidden files-multi-count;; click panel-toggle:Changes;; sleep 800;; wait-review Added:new_feature.txt,Added:notes_extra.txt,Modified:edit.txt;; shot e2e-files-head-changes-jump;; quit"

# Folder badges, file types and the terminal group's add button with an editor tab open.
ICON="$WORK/icons"
mkdir -p "$ICON"/{crates,docs,scripts,src,tests,site/assets/{fonts,img}}
touch "$ICON"/{Cargo.toml,Cargo.lock,AGENTS.md,README.md,build.rs,site/index.html,site/assets/{app.css,app.js,app.ts}}
run files-icons 50 "sleep 1000;; action add-project $ICON;; sleep 1200;; action editor;; wait-tree site;; click tree:site;; wait-tree site/assets;; click tree:site/assets;; wait-tree site/assets/app.js;; click tree:site/assets/app.js;; wait-open site/assets/app.js;; sleep 600;; shot e2e-explorer-icons;; click new-tab;; wait-tabs 0:2 1:3;; quit"

# Finder -> Code Editor file copy/paste & drag-drop into folders:
# - Cmd+V pastes Finder clipboard files + folders into the clicked folder,
# - pasting again creates non-destructive `<name> copy.<ext>` without overwriting,
# - Cmd+C inside the file tree + Cmd+V into another folder copies cleanly,
# - dropping an external file onto a folder row copies it directly into that folder.
FCP="$WORK/files-paste"; EXT="$WORK/finder-ext"
mkdir -p "$FCP/assets" "$FCP/src" "$EXT/icons/sub"
printf 'hello-from-finder\n' > "$EXT/logo.txt"
printf '<svg/>\n' > "$EXT/icons/sub/arrow.svg"
printf 'dropped-from-finder\n' > "$EXT/dropped.txt"
printf 'fn main() {}\n' > "$FCP/src/main.rs"
run files-copy-paste 60 "sleep 1000;; action add-project $FCP;; sleep 1200;; action editor;; sleep 600;; wait-tree assets;; set-clipboard-files $EXT/logo.txt|$EXT/icons;; click tree:assets;; sleep 300;; key cmd+v;; sleep 700;; expect-file $FCP/assets/logo.txt hello-from-finder;; expect-file $FCP/assets/icons/sub/arrow.svg <svg/>;; wait-tree assets/logo.txt;; click tree:assets;; sleep 250;; key cmd+v;; wait-toast Pasted 2 items into assets;; click tree:assets/logo.txt;; sleep 250;; key cmd+c;; sleep 300;; click tree:src;; sleep 250;; key cmd+v;; sleep 700;; expect-file $FCP/src/logo.txt hello-from-finder;; drop tree:src $EXT/dropped.txt;; sleep 700;; expect-file $FCP/src/dropped.txt dropped-from-finder;; shot e2e-files-copy-paste;; quit"

# Regression guard: selecting text in the Terminal while a PDF is open (beside it, Split beside
# Terminal) and highlighted in the Files tree must copy the selected terminal text (never the PDF
# file), and pressing Cmd+V in the focused Terminal while hovering over the Files tree must paste
# text into the terminal rather than duplicating files on disk.
run terminal-copy-over-pdf 60 "sleep 1000;; action add-project $DOCS;; sleep 1200;; action editor;; sleep 600;; wait-tree report.pdf;; click tree:report.pdf;; wait-doc kind=pdf state=ready;; key cmd+c;; wait-toast Copied report.pdf to clipboard;; click stage-split-toggle;; sleep 500;; expect-shown pane:2;; click pane:2;; sleep 250;; keys clear; printf 'ID_65633574\\n'\\r;; wait-screen ID_65633574;; click tree:report.pdf;; sleep 200;; mouse down pane:2@0.01,0.015;; sleep 80;; mouse drag pane:2@0.75,0.18;; sleep 100;; mouse up pane:2@0.75,0.18;; sleep 200;; mouse move tree:report.pdf@0.5,0.5;; sleep 150;; key cmd+c;; sleep 250;; keys cat > $WORK/term-pasted.txt\\r;; sleep 200;; key cmd+v;; sleep 250;; key enter;; key ctrl+d;; sleep 400;; expect-file $WORK/term-pasted.txt ID_65633574;; keys [ ! -e '$DOCS/report copy.pdf' ] && echo NO_DUP_PDF > $WORK/no-dup.txt\\r;; sleep 300;; expect-file $WORK/no-dup.txt NO_DUP_PDF;; shot e2e-terminal-copy-over-pdf;; quit"

# Editor viewers hardening:
# - Opening a 2.6 MB single-line minified HTML (like Draw.io exports) renders cleanly in the
#   virtualized fast viewer with 0 crash and offers Open in Browser,
# - Opening a .bin binary file opens an informative unsupported-binary card instead of failing silently.
VH="$WORK/viewers-hardening"; mkdir -p "$VH"
python3 -c '
import sys, os
d = sys.argv[1]
with open(os.path.join(d, "huge-flow.html"), "w") as f:
    f.write("<!DOCTYPE html>\n<html><body><div data-mx=\"" + ("A" * 2_600_000) + "\"></div></body></html>\n")
with open(os.path.join(d, "firmware.bin"), "wb") as f:
    f.write(b"\x00\x01\x02\x03BINARY_FIRMWARE_PAYLOAD\x00\xff\xfe" * 64)
with open(os.path.join(d, "rows.json"), "w") as f:
    f.writelines("    \"row%d\": \"hello world, sample text\",\n" % i for i in range(16000))
' "$VH"
run editor-virtual-scroll 45 "sleep 1000;; action add-project $VH;; sleep 1100;; open-file $VH/rows.json;; wait-shown virtual-rows-filled;; scroll editor-text -300;; sleep 800;; expect-shown virtual-rows-filled;; shot e2e-viewer-scrolled;; open-file $VH/rows.json:12001;; sleep 600;; wait-caret 12001;; expect-shown virtual-rows-filled;; quit"
run editor-viewers-hardening 60 "sleep 1000;; action add-project $VH;; sleep 1200;; open-file $VH/huge-flow.html;; sleep 1000;; expect-shown editor-text;; expect-shown editor-open-browser;; shot e2e-viewer-huge-html;; open-file $VH/firmware.bin;; sleep 800;; wait-doc kind=unsupported state=failed;; expect-shown doc-body;; shot e2e-viewer-binary;; quit"


# Terminal tabs (v1.1): drag a tab along the strip to reorder; drop it on a pane's right half to
# make it a split of the tab in view. Ctrl+D in a shell closes its pane.
run tabs 60 "sleep 1000;; action add-project $P2;; sleep 1200;; action new-tab;; sleep 800;; action new-tab;; sleep 800;; wait-tabs 0:2 1:3 2:4;; mouse down tab:2;; sleep 120;; mouse drag tab:2@0.3,0.5;; sleep 120;; mouse drag tab:1@0.5,0.5;; sleep 120;; mouse drag tab:0@0.2,0.5;; sleep 150;; mouse up tab:0@0.2,0.5;; sleep 400;; wait-tabs 0:4 1:2 2:3;; mouse down tab:1;; sleep 120;; mouse drag tab:1@0.5,0.9;; sleep 120;; mouse drag pane:4@0.7,0.5;; sleep 120;; mouse drag pane:4@0.92,0.5;; sleep 150;; shot e2e-tab-drop;; mouse up pane:4@0.92,0.5;; sleep 500;; wait-tabs 0:4,2 1:3;; quit"

# The open tab dragged onto its own pane: the tab looked at before it shows, and the open tab is
# dropped beside it. Then the merged tab, held over the first tab in the strip, makes that one
# show (spring-loaded), and is dropped beside its pane.
run tab-open-split 60 "sleep 1000;; action add-project $P2;; sleep 1200;; action new-tab;; sleep 800;; action new-tab;; sleep 800;; wait-tabs 0:2 1:3 2:4;; mouse down tab:2;; sleep 120;; mouse drag tab:2@0.5,0.9;; sleep 120;; mouse drag pane:4@0.5,0.5;; sleep 300;; mouse drag pane:3@0.7,0.5;; sleep 120;; mouse drag pane:3@0.92,0.5;; sleep 150;; shot e2e-tab-open-split;; mouse up pane:3@0.92,0.5;; sleep 500;; wait-tabs 0:2 1:3,4;; mouse down tab:1;; sleep 120;; mouse drag tab:1@0.6,0.5;; sleep 120;; mouse drag tab:0@0.5,0.5;; sleep 700;; mouse drag tab:0@0.5,0.9;; sleep 120;; mouse drag pane:2@0.7,0.5;; sleep 120;; mouse drag pane:2@0.92,0.5;; sleep 150;; mouse up pane:2@0.92,0.5;; sleep 500;; wait-tabs 0:2,3,4;; quit"

# ⌘F with the keyboard in the editor searches the file (all matches found, Enter steps); `:N`
# goes to line N. ⌘F in a terminal still searches the pane (scenario `find`).
run editor-find 50 "sleep 1000;; action add-project $P1;; sleep 1200;; write-file $P1/find.txt one two one\\nthree\\nfour one\\n;; open-file $P1/find.txt;; sleep 800;; click editor-text;; sleep 300;; key cmd+f;; sleep 300;; keys one;; wait-find 3;; key enter;; sleep 200;; key cmd+f;; sleep 300;; keys :3\\r;; wait-caret 3;; sleep 300;; wait-editor one two one\\nthree\\nfour one\\n;; quit"
# A pane header dragged onto another pane's lower half moves the pane there. A pane made by a
# split starts at its final size: its PTY is never resized afterwards.
run pane-drag 50 "sleep 1000;; action add-project $P2;; sleep 1200;; action split-right;; sleep 1500;; wait-tabs 0:2,3;; expect-resizes 3 0;; mouse down pane-header:2@0.3,0.5;; sleep 120;; mouse drag pane-header:2@0.4,0.6;; sleep 120;; mouse drag pane:3@0.5,0.7;; sleep 120;; mouse drag pane:3@0.5,0.92;; sleep 150;; mouse up pane:3@0.5,0.92;; sleep 500;; wait-tabs 0:3,2;; quit"

# The file tree's own actions: a new file (named in place, then opened), renamed in place (the
# open file follows), and a nested folder.
F="$WORK/files"; mkdir -p "$F"; printf 'x\n' > "$F/a.txt"
# Esc in the files filter empties it (the whole tree is back).
run explorer-filter-esc 40 "sleep 1000;; action add-project $T;; sleep 1500;; action editor;; sleep 600;; wait-tree edit.txt;; click files-filter;; sleep 300;; keys zzz;; sleep 500;; expect-hidden tree:edit.txt;; key esc;; sleep 500;; expect-shown tree:edit.txt;; quit"
run files-actions 50 "sleep 1000;; action add-project $F;; sleep 1500;; action editor;; sleep 600;; wait-tree a.txt;; sleep 300;; click files-button:0;; sleep 400;; keys hello.txt\\r;; wait-open hello.txt;; wait-tree hello.txt;; action rename hello.txt;; sleep 400;; keys renamed\\r;; wait-tree renamed.txt;; wait-open renamed.txt;; click files-button:1;; sleep 400;; keys docs/api\\r;; wait-tree docs;; shot e2e-files;; quit"
run ctrl-d 40 "sleep 1000;; action add-project $P1;; sleep 1200;; action split-right;; sleep 2600;; wait-tabs 0:2,3;; key ctrl+d;; wait-tabs 0:2;; sleep 300;; key ctrl+d;; wait-tabs 0:4;; sleep 600;; key ctrl+d;; wait-tabs 0:5;; quit"
if selected history-setup; then
    HS="$WORK/forge-setup"
    git clone -q "$R" "$HS"
    git -C "$HS" remote set-url origin https://gitlab.example.com/group/project.git
    start_setup="sleep 1000;; action add-project $HS;; sleep 1500;; hook 2 claude SessionStart;; sleep 300;; wait-snapshot;; action history;; wait-shown history-tab:ci;; click history-tab:ci"
    setup_kind=guide
    if [[ -f /opt/homebrew/bin/brew || -f /usr/local/bin/brew ]]; then setup_kind=install; fi
    missing="wait-shown forge-connection;; expect-hidden forge-$setup_kind-true;; wait-shown forge-$setup_kind-false;; wait-shown forge-retry-false;; shot setup-missing;; click forge-retry-false;; sleep 850;; wait-shown forge-retry-false"
    links="click history-links;; wait-shown history-web:Pipelines;; expect-shown history-web:Issues;; shot history-links;; key esc;; sleep 300"
    TERNARYCODE_GLAB="$WORK/bin/missing-glab" run history-setup-missing 50 "$start_setup;; $missing;; $links;; click history-tab:prs;; wait-shown forge-$setup_kind-false;; click history-tab:issues;; wait-shown forge-$setup_kind-false;; quit"
    cat > "$WORK/bin/auth-glab" <<'GLAB'
#!/bin/sh
if [ ! -f "$0.ready" ]; then
    case "$*" in
        "api --hostname gitlab.example.com user --silent") echo 'glab: 401 Unauthorized (HTTP 401)' >&2 ;;
        *) echo 'glab: 404 Project Not Found (HTTP 404)' >&2 ;;
    esac
    exit 1
fi
case "$1 $2 $3 $4" in
    "api --hostname gitlab.example.com projects/group%2Fproject/pipelines?per_page=30")
        echo '[{"id":73,"ref":"main","status":"success"}]' ;;
    *) echo '[]' ;;
esac
GLAB
    chmod +x "$WORK/bin/auth-glab"
    TERNARYCODE_GLAB="$WORK/bin/auth-glab" run history-setup-login 50 "$start_setup;; wait-shown forge-connection;; wait-shown forge-login-false;; wait-shown forge-retry-false;; shot setup-login;; write-file $WORK/bin/auth-glab.ready yes;; click forge-retry-false;; wait-shown history-run:73;; expect-hidden forge-login-false;; quit"
    # Exercise the real button, shell and automatic reload, never the user's CLIs.
    for host in github.com gitlab.com; do
        git -C "$HS" remote set-url origin "https://$host/group/project.git"
        fake="$WORK/bin/test-$host"
        cat > "$fake" <<'LOGIN'
#!/bin/sh
host=${0##*/test-}
if [ "$*" = "auth login --hostname $host --web" ]; then
    sleep 1
    touch "$0.ready"
    exit 0
fi
if [ ! -f "$0.ready" ]; then
    if [ "$*" = "api --hostname $host user --silent" ]; then echo "HTTP 401" >&2
    else echo "HTTP 404" >&2; fi
    exit 1
fi
case "$*" in
    "api --hostname github.com repos/group/project/actions/runs?per_page=30")
        echo '{"workflow_runs":[{"id":74,"head_branch":"main","conclusion":"success"}]}' ;;
    "api --hostname gitlab.com projects/group%2Fproject/pipelines?per_page=30")
        echo '[{"id":74,"ref":"main","status":"success"}]' ;;
    "api --hostname github.com "*jobs*) echo '{"jobs":[]}' ;;
    *) echo '[]' ;;
esac
LOGIN
        chmod +x "$fake"
        TERNARYCODE_GH="$fake" TERNARYCODE_GLAB="$fake" TERNARYCODE_DEV_WAIT=14 run "history-setup-${host%.com}" 50 "$start_setup;; wait-shown forge-login-false;; click forge-login-false;; wait-shown history-run:74;; expect-hidden forge-login-true;; quit"
    done
fi
if selected history-gitlab-ci; then
    HR="$WORK/gitlab"
    git clone -q "$R" "$HR"
    git -C "$HR" remote set-url origin https://gitlab.com/example/sub/forge.git
    cat > "$WORK/bin/glab" <<'GLAB'
#!/bin/sh
case "$1 $2 $3 $4" in
    "api --hostname gitlab.com projects/example%2Fsub%2Fforge/pipelines?per_page=30")
        printf '[{"id":53,"iid":9,"ref":"main","name":"Release pipeline","status":"running","source":"push","sha":"%s"},' "$(git rev-parse HEAD)"
        echo '{"id":52,"iid":8,"ref":"main","sha":"a3fedb91","status":"success","source":"push"},
              {"id":51,"iid":7,"ref":"main","sha":"c172212e","status":"failed","source":"web"},
              {"id":50,"iid":6,"ref":"main","sha":"f99d1053","status":"success","source":"push"}]' ;;
    "api --hostname gitlab.com projects/example%2Fsub%2Fforge/pipelines/53/jobs?per_page=100&page=1")
        echo '[{"id":67,"stage":"test","name":"Unit tests","status":"success"},{"id":68,"stage":"deploy","name":"Deploy to staging","status":"running"}]' ;;
    *) echo '[]' ;;
esac
GLAB
    chmod +x "$WORK/bin/glab"
    TERNARYCODE_GLAB="$WORK/bin/glab" run history-gitlab-ci 55 "sleep 1000;; action add-project $HR;; sleep 1500;; hook 2 claude SessionStart;; sleep 300;; wait-snapshot;; action history;; wait-shown history-tab:ci;; click history-tab:ci;; wait-shown history-run:53;; wait-shown history-run:52;; wait-shown ci-job:67;; wait-shown ci-job:68;; sleep 300;; shot history-gitlab-ci;; quit"
fi
# Remote history responds with mixed Markdown/HTML without a real account or network.
if selected history-forge; then
    HR="$WORK/forge"
    git clone -q "$R" "$HR"
    git -C "$HR" remote set-url origin https://github.com/example/forge.git
    cat > "$WORK/bin/gh" <<'GH'
#!/bin/sh
case "$1 $2" in
    'pr list')
        printf '43\thttps://github.com/example/forge/pull/43\tfalse\tdependabot/github_actions/actions/upload-artifact-7.0.2\tapp/dependabot\tSUCCESS\tchore(deps): Bump actions/upload-artifact from 7.0.1 to 7.0.2\n'
        printf '42\thttps://github.com/example/forge/pull/42\tfalse\tfix/retry\tmaria\tFAILURE\tRetry downloads after a rate limit\n'
        printf '37\thttps://github.com/example/forge/pull/37\ttrue\tfeat/history\tleo\tPENDING\tImprove keyboard navigation in history\n' ;;
    'pr view')
        if [ "$3" = 43 ]; then
            printf '%s\n' '{"number":43,"title":"chore(deps): Bump actions/upload-artifact from 7.0.1 to 7.0.2","url":"https://github.com/example/forge/pull/43","author":{"login":"app/dependabot"},"headRefName":"dependabot/github_actions/actions/upload-artifact-7.0.2","baseRefName":"main","body":"Bumps [actions/upload-artifact](https://github.com/actions/upload-artifact) from 7.0.1 to 7.0.2.\n<details>\n<summary>Release notes</summary>\n<p><em>Sourced from <a href=\"https://github.com/actions/upload-artifact/releases\">release notes</a>.</em></p>\n<blockquote><h2>v7.0.2</h2><ul><li>Improves retries after HTTP 429.</li><li>Updates <code>@actions/artifact</code> to v6.3.1.</li></ul></blockquote>\n</details>\n<details><summary>Commits</summary><ul><li>Prepare release</li></ul></details>\n\n[![Compatibility score](https://example.org/image)](https://example.org/score)\n\nYou can trigger a rebase by commenting `@dependabot rebase`.\n\n[//]: # (dependabot-automerge-start)"}'
        else
            printf '%s\n' '{"number":42,"title":"Retry downloads after a rate limit","url":"https://github.com/example/forge/pull/42","author":{"login":"maria"},"headRefName":"fix/retry","baseRefName":"main","body":"## Summary\nUse **Retry-After** for failed downloads.\n\n- [x] Parse the header\n- [ ] Add integration tests","comments":[{"author":{"login":"leo"},"body":"Please cover `429` in CI."}]}'
        fi ;;
    'api --hostname')
        case "$3/$4" in
            github.com/repos/example/forge/actions/runs\?per_page=30)
                echo '{"workflow_runs":[{"id":81,"name":"Continuous integration","display_title":"Improve keyboard navigation","head_branch":"main","head_sha":"ad73c41d5252","event":"push","status":"in_progress"},{"id":80,"name":"Release","display_title":"Ship desktop builds","head_branch":"release","event":"push","status":"completed","conclusion":"failure"}]}' ;;
            github.com/repos/example/forge/actions/runs/81/jobs*)
                echo '{"jobs":[{"id":91,"name":"Lint and format","status":"completed","conclusion":"success"},{"id":92,"name":"Test workspace on macOS","status":"in_progress","steps":[{"name":"Run cargo test","status":"in_progress"}]}]}' ;;
            github.com/repos/example/forge/actions/runs/80/jobs*)
                echo '{"jobs":[{"id":90,"name":"Build installer","status":"completed","conclusion":"failure","steps":[{"name":"Checkout","conclusion":"success"},{"name":"Compile","conclusion":"failure"}]}]}' ;;
            *) echo '[]' ;;
        esac ;;
    'api '*42*) echo '[{"user":{"login":"leo"},"path":"src/client.rs","line":83,"body":"Handle a missing **header** here."}]' ;;
    'issue list') echo '[{"number":8,"title":"Missing download after retry","url":"https://github.com/example/forge/issues/8","author":{"login":"alex"},"labels":[{"name":"bug"}]}]' ;;
    'issue view') printf '%s\n' '{"number":8,"title":"Missing download after retry","url":"https://github.com/example/forge/issues/8","author":{"login":"alex"},"labels":[{"name":"bug"}],"body":"## Steps\n1. Start a download\n2. Retry after a timeout","comments":[{"author":{"login":"maria"},"body":"Confirmed on **macOS**."}]}' ;;
    *) echo '[]' ;;
esac
GH
    chmod +x "$WORK/bin/gh"
    ci_checks="click history-tab:ci;; wait-shown history-run:81;; wait-shown ci-job:92;; wait-shown ci-refresh;; click ci-refresh;; wait-shown ci-job:91;; sleep 450;; shot history-ci;; click history-run:80;; wait-shown ci-job:90;; expect-hidden ci-job:92;; shot history-ci-failure"
    local_pr="wait-shown history-pr:43;; click history-pr:43;; wait-shown history-pr-fix-wt;; wait-shown history-fold:1;; shot history-pr;; click history-fold:1;; sleep 350;; shot history-expanded"
    other_pr="click history-pr:42;; wait-shown history-pr-fix-ci;; shot history-comments"
    issue="click history-tab:issues;; wait-shown history-issue:8;; click history-issue:8;; wait-shown history-issue-fix-wt;; shot history-issue"
    changes="action review;; wait-shown review-file:edit.txt;; wait-shown ship-message;; wait-shown ship-more;; click ship-more;; wait-shown ship-pick:PullRequest;; click ship-pick:PullRequest;; wait-shown ship-branch-link;; shot history-changes"
    TERNARYCODE_GH="$WORK/bin/gh" run history-forge 75 "sleep 1000;; action add-project $HR;; sleep 1500;; hook 2 claude SessionStart;; sleep 300;; wait-snapshot;; action history;; wait-shown history-tab:prs;; click history-tab:prs;; $local_pr;; $other_pr;; $issue;; $ci_checks;; write-file $HR/edit.txt line 1\\nline 2 changed\\nline 3\\n;; write-file $HR/settings.rs pub struct Settings;\\n;; sleep 800;; $changes;; chat-demo theme-light;; sleep 400;; shot history-changes-light;; quit"
fi

# Review opened from "N changed" shows those N, since the last commit, in the Code drawer (not a
# page of its own). A new folder made before the agent started: the agent's own run has nothing,
# so Review from the agent falls back to the last commit; asked for the run, it says why it is
# empty and offers the changes since the last commit. Full screen and back with Esc.
RS="$WORK/scope"; mkdir -p "$RS" && (cd "$RS" && git init -q -b main && printf 'one\n' > a.txt && git add -A && git -c user.name=t -c user.email=t@t commit -qm init && mkdir -p notes && printf 'x\n' > notes/n1.md && printf 'y\n' > notes/n2.md)
run review-scope 70 "sleep 1000;; action add-project $RS;; sleep 1500;; hook 2 claude SessionStart;; sleep 300;; wait-snapshot;; action review;; wait-review Added:notes/n1.md,Added:notes/n2.md;; expect-review Head drawer;; expect-shown review-dir:notes;; action review-agent;; wait-review Added:notes/n1.md,Added:notes/n2.md;; expect-review Head drawer;; click review-base:Run;; sleep 800;; wait-review ;; expect-review Run drawer;; expect-shown review-show-head;; shot e2e-review-scope-empty;; click review-show-head;; wait-review Added:notes/n1.md,Added:notes/n2.md;; expect-review Head drawer;; shot e2e-review-drawer;; quit"

run review 60 "sleep 1000;; action add-project $R;; sleep 1200;; hook 2 claude SessionStart;; sleep 300;; wait-snapshot;; write-file $R/edit.txt line 1\\nline 2 changed\\nline 3\\n;; write-file $R/new.txt brand new\\n;; rm-file $R/gone.txt;; sleep 300;; action review;; sleep 1500;; wait-review Added:new.txt,Deleted:gone.txt,Modified:edit.txt;; quit"

# Shell integration (OSC 133) with the user's own shell configuration: a quick failure stays
# quiet; a long one is reported as failed with its exit code.
run shell-integration 60 "sleep 1000;; action add-project $P1;; sleep 2500;; keys false\\r;; sleep 1000;; wait-status idle;; keys sleep 11; false\\r;; sleep 12500;; wait-status failed;; quit"

run find 40 "sleep 1000;; action add-project $P1;; sleep 1200;; keys seq 1 300\\r;; sleep 800;; action find;; sleep 400;; keys 150;; wait-shown terminal-find:1;; key enter;; sleep 400;; key esc;; wait-hidden terminal-find:1;; action find-all;; wait-shown palette;; keys 27;; wait-shown palette-row:0;; key enter;; wait-hidden palette;; quit"

# A plain project offers Git in Changes and the sidebar. Cancelling leaves
# the folder alone. Until the first commit a worktree must lead back to Changes.
GI="$WORK/plain-project"
mkdir -p "$GI"
printf 'first file\n' > "$GI/readme.txt"
git_open="sleep 1000;; action add-project $GI;; sleep 1400;; action review;; wait-shown review-git-setup;; shot git-start;; click review-git-setup;; wait-shown dialog-ok;; key esc;; wait-hidden dialog-ok;; expect-not-file $GI/.git/HEAD ref:"
git_setup="right-click project:plain-project;; wait-shown project-init-git;; click project-init-git;; wait-shown dialog-ok;; shot git-confirm;; click dialog-ok;; wait-review Added:readme.txt;; wait-hidden review-git-setup"
git_first="right-click project:plain-project;; wait-shown project-new-worktree;; click project-new-worktree;; wait-shown dialog-ok;; sleep 450;; expect-hidden worktree-name;; shot git-first-commit;; click dialog-ok;; wait-hidden dialog-ok"
git_commit="wait-shown ship-go;; click ship-go;; wait-shown ship-act-done;; click ship-act-done;; sleep 500;; right-click project:plain-project;; wait-shown project-new-worktree;; click project-new-worktree;; wait-shown worktree-name;; expect-shown select:worktree-base;; expect-hidden select:worktree-agent;; key esc"
GIT_AUTHOR_NAME=Test GIT_AUTHOR_EMAIL=t@example.org GIT_COMMITTER_NAME=Test GIT_COMMITTER_EMAIL=t@example.org GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null \
    run worktree-init-git 50 "$git_open;; $git_setup;; $git_first;; $git_commit;; quit"

# Worktrees: Run Agent → New worktree makes one beside the repository (its ignored .env copied)
# and lists it under the project; Review shows its branch since it left main (a commit and a file
# not committed); Merge types the merge in the project's terminal; once merged, Remove takes the
# folder and the branch away.
W="$WORK/wtrepo"; mkdir -p "$W"
(cd "$W" && git init -q -b main && git config user.name t && git config user.email t@t && printf '.env\n' > .gitignore && printf 'KEY=1\n' > .env && printf 'one\n' > a.txt && git add -A && git commit -qm init)
WT="$WORK/wtrepo.worktrees/feat"
run worktree 90 "sleep 1000;; action add-project $W;; sleep 1500;; action worktree none feat main;; wait-project feat;; sleep 800;; expect-project feat;; expect-shown project:feat;; expect-file $WT/.env KEY=1;; expect-file $WT/a.txt one;; keys echo two >> a.txt && git commit -qam work && echo new > b.txt\\r;; sleep 1500;; action review;; sleep 1500;; wait-review Added:b.txt,Modified:a.txt;; shot e2e-worktree-review;; key esc;; sleep 400;; write-file $WT/b.txt new\\n;; rm-file $WT/b.txt;; sleep 800;; action merge-worktree;; sleep 500;; expect-dialog open;; click dialog-ok;; sleep 400;; expect-project wtrepo;; wait-screen Merge made;; wait-toast Merged tc/feat;; expect-file $W/a.txt two;; action select-name feat;; sleep 600;; action remove-worktree;; sleep 500;; expect-dialog open;; shot e2e-worktree-remove;; click dialog-ok;; sleep 2500;; expect-hidden project:feat;; expect-not-file $WT/a.txt one;; quit"

# A failed copy after worktree creation must leave the checkout accessible.
if selected worktree-setup-failure; then
    printf '[worktree]\ncopy = ["missing.local"]\n' > "$W/.ternarycode.toml"
    run worktree-setup-failure 40 "sleep 1000;; action add-project $W;; sleep 1500;; action worktree none recover main;; wait-project recover;; wait-toast setup failed;; wait-shown project:recover;; expect-file $WORK/wtrepo.worktrees/recover/.git gitdir;; quit"
fi

# Worktree nested agents & redesigned sidebar hierarchy:
# - idle root zsh is hidden while a worktree is selected,
# - multiple agents inside a worktree render at Level 2 under the worktree row,
# - outer Level-1 rail continues cleanly to subsequent worktrees,
# - fold/unfold caret toggles worktree sessions without switching focus,
# - clicking root project reveals root's own tab while active worktree agents stay visible.
WA="$WORK/wt-agents"; mkdir -p "$WA"
(cd "$WA" && git init -q -b main && git config user.name t && git config user.email t@t && printf 'hello\n' > README.md && git add -A && git commit -qm init)
WT1="$WORK/wt-agents.worktrees/update-readme-2"
run worktree-sidebar-agents 90 "sleep 1000;; action add-project $WA;; sleep 1400;; action worktree none update-readme-2 main;; wait-project update-readme-2;; sleep 800;; action new-tab;; sleep 800;; hook 4 claude UserPromptSubmit - gausah baca codebase;; sleep 250;; hook 5 codex UserPromptSubmit - hai;; sleep 250;; write-file $WT1/README.md updated readme\\n;; sleep 600;; action worktree none z-fix-auth main;; wait-project z-fix-auth;; sleep 800;; action select-name update-readme-2;; sleep 600;; expect-project update-readme-2;; expect-hidden session-pane:2;; expect-shown project:update-readme-2;; expect-shown project:z-fix-auth;; expect-shown session-pane:4;; expect-shown session-pane:5;; shot e2e-worktree-sidebar-agents;; click session-pane:4;; sleep 400;; expect-tab 0;; click session-pane:5;; sleep 400;; expect-tab 1;; click wt-fold:update-readme-2;; sleep 400;; expect-hidden session-pane:4;; expect-hidden session-pane:5;; shot e2e-worktree-sidebar-folded;; click wt-fold:update-readme-2;; sleep 400;; expect-shown session-pane:4;; expect-shown session-pane:5;; click project:wt-agents;; sleep 500;; expect-project wt-agents;; expect-shown session-pane:2;; expect-shown session-pane:4;; expect-shown session-pane:5;; shot e2e-worktree-sidebar-root;; quit"

# Worktree Merge UX:
# - Empty worktree (0 commits, 0 uncommitted files): Merge is disabled and does not spawn a no-op tab,
# - Uncommitted-only worktree (0 commits, 1 untracked file): auto-enables Commit & Merge with editable message,
#   commits off-thread and merges into main cleanly,
# - Already-merged worktree: offers Remove Worktree directly as primary CTA.
WM="$WORK/wt-merge"; mkdir -p "$WM"
(cd "$WM" && git init -q -b main && git config user.name t && git config user.email t@t && printf 'init\n' > README.md && git add -A && git commit -qm init)
WMWT="$WORK/wt-merge.worktrees/update-readme-2"
run worktree-merge-ux 90 "sleep 1000;; action add-project $WM;; sleep 1400;; action worktree none update-readme-2 main;; wait-project update-readme-2;; sleep 800;; action merge-worktree;; sleep 600;; expect-dialog open;; shot e2e-wt-merge-empty;; key enter;; sleep 300;; click dialog-ok;; sleep 300;; expect-dialog open;; expect-project update-readme-2;; key esc;; sleep 300;; expect-dialog closed;; write-file $WMWT/readme2.md hello from worktree\\n;; sleep 800;; action merge-worktree;; sleep 600;; expect-dialog open;; expect-shown merge-commit-toggle;; expect-shown merge-commit-msg;; expect-shown merge-review-first;; shot e2e-wt-merge-uncommitted;; click dialog-ok;; sleep 1200;; expect-project wt-merge;; wait-screen Merge made;; wait-toast Merged tc/update-readme-2;; expect-file $WM/readme2.md hello from worktree;; action select-name update-readme-2;; sleep 800;; action merge-worktree;; sleep 600;; expect-dialog open;; shot e2e-wt-merge-already;; click dialog-ok;; sleep 500;; expect-dialog open;; click dialog-ok;; sleep 2500;; expect-hidden project:update-readme-2;; quit"

# The commit box: the message comes from the agent's task and last words; a file left out of
# the commit stays out; Commit & Push sends the rest to the remote (a local bare repository:
# no pages, so no pull request).
SH="$WORK/ship"; mkdir -p "$SH"
(cd "$SH" && git init -q -b main && git config user.name t && git config user.email t@t && printf 'one\n' > a.txt && printf 'keep\n' > b.txt && git add -A && git commit -qm init && git init -q --bare -b main "$WORK/ship-remote.git" && git remote add origin "$WORK/ship-remote.git" && git push -q -u origin main && printf 'two\n' > a.txt && printf 'not this\n' > b.txt)
run ship 60 "sleep 1000;; action add-project $SH;; sleep 1500;; hook 2 claude UserPromptSubmit - Discuss unrelated roadmap ideas;; sleep 300;; hook 2 claude Stop - This conversation does not describe a commit.;; sleep 300;; action review;; wait-review Modified:a.txt,Modified:b.txt;; wait-shown ship-go;; click review-in:b.txt;; sleep 400;; shot e2e-ship;; click ship-go;; wait-shown ship-act-done;; focus-pane 0;; keys git -C $WORK/ship-remote.git log -1 --format=MSG:%s/%b main; git diff --quiet -- b.txt || echo B-LEFT-OUT\\r;; wait-screen MSG:Update a.txt/;; wait-screen B-LEFT-OUT;; quit"
if { [ -z "$ONLY" ] || [[ ship == *"$ONLY"* ]]; } && [ "$(git --git-dir="$WORK/ship-remote.git" log -1 --format=%B main)" != "Update a.txt" ]; then
    echo "FAIL  ship used unrelated conversation text in the commit"
    FAIL=$((FAIL + 1))
fi


# Ground-up ADE redesign E2E checks:
# 1. Wide Code Editor (>= 60% width in Bottom & Right dock), collapsible drawer tabs,
#    Drawer maximize/restore, and ToggleDrawer when Code Editor hidden.
run panel 70 "sleep 1000;; action add-project $R;; sleep 1200;; write-file $R/edit.txt line 1\\nline 2 changed\\nline 3\\n;; sleep 1500;; expect-hidden panel;; expect-shown stage;; action review;; sleep 800;; expect-shown panel;; expect-shown stage;; shot e2e-panel-changes;; action expand-panel;; sleep 500;; expect-shown panel;; expect-hidden stage;; action expand-panel;; sleep 500;; expect-shown stage;; action history;; sleep 800;; expect-shown panel;; action editor;; sleep 800;; expect-shown panel;; action editor;; sleep 500;; expect-hidden panel;; action drawer;; sleep 600;; expect-shown panel;; click panel-close;; sleep 500;; expect-hidden panel;; action review;; sleep 600;; action zen;; sleep 500;; expect-hidden panel;; expect-hidden nav:automations;; expect-shown stage;; action zen;; sleep 500;; expect-shown panel;; expect-shown nav:automations;; quit"

# 2. Project-nested agent session history inside the left workspace sidebar tree (collapsed by default + inline fold/unfold).
run sessions 50 "sleep 1000;; action add-project $P1;; sleep 1200;; expect-shown session:1:0;; action add-project $P2;; sleep 1200;; expect-project beta;; expect-shown session:3:0;; expect-hidden session:1:0;; action new-tab;; sleep 800;; expect-shown session:3:1;; expect-tab 1;; click session:3:0;; sleep 500;; expect-tab 0;; shot e2e-sessions;; click project:alpha;; sleep 600;; expect-project alpha;; expect-shown session:1:0;; expect-hidden session:3:0;; quit"

# 2a. Multi-agent split panes & auto-expanded Active projects: every split agent appears as its own
# sidebar row, clicking switches directly to that pane, and ALL projects in Active stay expanded
# simultaneously showing their agents even when another project is selected.
run active-agents-sidebar 60 "sleep 1000;; action add-project $P1;; sleep 1200;; action split-right;; sleep 1000;; wait-tabs 0:2,3;; hook 2 claude UserPromptSubmit - First agent task;; sleep 200;; hook 3 claude UserPromptSubmit - Second agent task;; sleep 400;; expect-shown session-pane:2;; expect-shown session-pane:3;; click session-pane:2;; sleep 300;; click session-pane:3;; sleep 300;; mouse move stage@0.5,0.5;; sleep 200;; action add-project $P2;; sleep 1200;; hook 5 claude UserPromptSubmit - Beta running task;; sleep 500;; expect-project beta;; expect-shown session-pane:2;; expect-shown session-pane:3;; expect-shown session-pane:5;; shot e2e-active-agents-sidebar;; click session-pane:2;; sleep 400;; expect-project alpha;; expect-shown session-pane:2;; expect-shown session-pane:3;; expect-shown session-pane:5;; quit"

# 2b. Sidebar scroll stability with 20 projects (with expanded sessions!) — verifies zero infinite scroll jump.
SCROLL_SCRIPT="sleep 800"
for i in $(seq -w 1 20); do
    PD="$WORK/proj-$i"
    mkdir -p "$PD"
    # Seed a fake Claude session under each project so expanding allocates real session rows!
    SLUG=$(python3 -c 'import os,re,sys; p=os.path.realpath(sys.argv[1]); print(re.sub(r"[^A-Za-z0-9]","-",p))' "$PD")
    mkdir -p "$TERNARYCODE_AGENT_HOME/.claude/projects/$SLUG"
    cat > "$TERNARYCODE_AGENT_HOME/.claude/projects/$SLUG/11111111-1111-1111-1111-1111111111${i}.jsonl" <<JSONL
{"type":"user","message":{"content":"work on proj-$i"},"gitBranch":"main"}
{"type":"ai-title","aiTitle":"Session proj-$i"}
JSONL
    SCROLL_SCRIPT="$SCROLL_SCRIPT;; action add-project $PD"
done
# One unread session below the fold must be reachable from the pinned header.
# Reading the remaining results should leave requests for input alone.
if selected sidebar-unread; then
    activity="$SCROLL_SCRIPT;; sleep 1100;; action select-name proj-01;; sleep 500"
    for pane in $(seq 2 2 40); do
        activity="$activity;; hook $pane claude UserPromptSubmit - Reviewing pane $pane"
    done
    activity="$activity;; hook 40 claude Stop - Review ready;; wait-shown sidebar-activity:unread;; expect-hidden session-pane:40;; remember-rects sidebar-group:active sidebar-activity:unread"
    activity="$activity;; scroll sidebar@0.5,0.6 -450;; sleep 550;; wait-hidden project:proj-01;; expect-same-rects sidebar-group:active sidebar-activity:unread;; scroll sidebar@0.5,0.6 900;; sleep 550;; wait-shown project:proj-01"
    activity="$activity;; click sidebar-activity:unread;; wait-project proj-20;; wait-shown session-pane:40;; wait-hidden sidebar-activity:unread;; wait-hidden project:proj-01"
    activity="$activity;; hook 2 claude PermissionRequest;; hook 4 claude Stop - First result;; hook 6 claude Stop - Second result;; wait-queue 3;; wait-shown sidebar-activity:unread"
    activity="$activity;; click sidebar-activity:unread;; wait-shown sidebar-result:4;; expect-shown sidebar-result:6;; click sidebar-mark-read;; wait-hidden sidebar-activity:unread;; wait-queue 1"
    run sidebar-unread 65 "$activity;; expect-shown sidebar-activity:waiting;; click sidebar-activity:waiting;; wait-project proj-01;; wait-shown session-pane:2;; quit"
fi

SCROLL_SCRIPT="$SCROLL_SCRIPT;; sleep 1000;; action select-name proj-01;; sleep 800;; expect-shown session:1:0;; scroll sidebar@0.5,0.5 -220;; sleep 300;; scroll sidebar@0.5,0.5 -220;; sleep 300;; scroll sidebar@0.5,0.5 -220;; sleep 300;; scroll sidebar@0.5,0.5 -220;; sleep 300;; expect-hidden project:proj-01;; expect-hidden session:1:0;; expect-shown project:proj-20;; shot e2e-ade-scroll;; scroll sidebar@0.5,0.5 440;; sleep 300;; scroll sidebar@0.5,0.5 440;; sleep 300;; expect-shown project:proj-01;; expect-shown session:1:0;; quit"
run ade-sidebar-scroll 90 "$SCROLL_SCRIPT"

# 3. Multi-account Profiles view, Account popup modal, Rate-Limit Manual & Auto Failover, and All-Agent Usage Monitor.
if [ -z "$ONLY" ] || [[ "usage-accounts usage-antigravity usage-codex usage-live usage-auto usage-auto-enable usage-auto-weekly usage-auto-monthly usage-auto-hook usage-auto-credits usage-auto-draft usage-switch usage-manage usage-last-tab" == *"$ONLY"* ]]; then
    USAGE="$WORK/usage"
    mkdir -p "$USAGE/bin" "$USAGE/personal" "$USAGE/work" "$USAGE/.gemini/antigravity-cli" \
        "$WORK/data-usage-accounts" "$WORK/data-usage-antigravity" "$WORK/keyring"
    # Use structured transports for app launches. Keep the standalone
    # AGY executable for tests of shell detection and quota display.
    mkdir -p "$USAGE/native"
    for cli in claude agy; do
        cp "$ROOT/scripts/e2e-native-chat.py" "$USAGE/native/$cli"
        chmod +x "$USAGE/native/$cli"
    done
    cat > "$USAGE/bin/agy" <<'SH'
#!/bin/sh
case "$*" in
    *--conversation*) echo "RESUMED:$*" ;;
esac
echo "AGY-STARTED"
sleep 180
exit 0
SH
    chmod +x "$USAGE/bin/agy"
    profile_usage() {
        printf '{"oauthAccount":{"accountUuid":"%s","emailAddress":"%s@example.test","planDisplayName":"Pro"},"cachedUsageUtilization":{"fetchedAtMs":%s000,"utilization":{"five_hour":{"utilization":%s},"seven_day":{"utilization":%s}}}}' "$1" "$1" "$(date +%s)" "$2" "$3"
    }
    profile_usage personal 13 8 > "$USAGE/personal/.claude.json"
    profile_usage work 74 39 > "$USAGE/work/.claude.json"
    cat > "$WORK/data-usage-accounts/settings.json" <<JSON
{"profiles":[{"id":"personal","agent":"claude","config_dir":"$USAGE/personal"},{"id":"work","agent":"claude","config_dir":"$USAGE/work"},{"id":"codex1","agent":"codex","use_default_auth":true}],
 "presets":[{"id":"claude","name":"Claude Code","agent":"claude","command":"$USAGE/native/claude"}],"integrations":{"claude":"off"},"browser_agents":false}
JSON
    personal="sleep 1000;; action add-project $P1;; sleep 1000;; wait-shown usage-focus:none;; action run-agent claude;; wait-chat-ready;; chat-send check login;; wait-chat-reply CLAUDE-ROOT:personal;; wait-shown usage-peak:personal:13;; expect-shown usage-window:personal:5h;; expect-shown usage-window:personal:Wk"
    accounts="click usage-meter;; wait-shown usage-selected:personal;; wait-shown usage-profile:work;; expect-hidden usage-confirm;; expect-shown usage-focus:personal;; key esc;; sleep 300;; action new-tab;; wait-tabs 0:2 1:3 2:4;; wait-shown usage-focus:none;; action run-agent-new-tab claude work;; wait-tabs 0:2 1:3 2:4 3:5;; wait-chat-ready;; chat-send check login;; wait-chat-reply CLAUDE-ROOT:work;; wait-shown usage-peak:work:74"
    grouped="click usage-meter;; wait-shown usage-selected:work;; shot e2e-usage-accounts;; write-file $USAGE/work/.claude.json $(profile_usage work 82 42);; wait-shown usage-peak:work:82;; click usage-provider:codex;; sleep 350;; expect-shown usage-peak:work:82;; click usage-manage;; wait-shown profile-more:codex1;; expect-hidden profile-more:personal;; click accounts-provider:claude;; wait-shown profile-more:personal;; expect-hidden profile-more:codex1;; shot e2e-accounts-grouped;; click account-view:Switching;; wait-hidden profile-more:personal;; expect-hidden accounts-provider:claude;; click account-view:Activity;; wait-shown accounts-provider:claude;; click account-view:Accounts;; wait-shown profile-more:personal;; key esc;; sleep 300;; click tab:1;; wait-shown usage-peak:personal:13"
    swap_claude="click chat-composer;; keys claude-unsent;; expect-chat-composer claude-unsent;; action resume-with-profile work;; wait-shown usage-peak:work:82;; wait-chat-ready;; expect-native-chat claude test-personal;; expect-chat-composer claude-unsent;; expect-shown usage-focus:work;; click tab:2;; wait-shown usage-focus:none;; click tab:3;; wait-shown usage-peak:work:82"
    TERNARYCODE_DEV_CHAT_BIN="$USAGE/native" TERNARYCODE_AGENT_HOME="$USAGE" run usage-accounts 95 "$personal;; $accounts;; $grouped;; $swap_claude;; restart-in-place;; sleep 2300;; wait-tabs 0:2 1:3 2:4 3:5;; wait-shown usage-peak:work:82;; quit"

    mkdir -p "$WORK/data-usage-codex"
    ln -s /bin/sleep "$USAGE/bin/codex"
    codex_usage() {
        printf '{"payload":{"rate_limits":{"plan_type":"free","primary":{"used_percent":%s,"window_minutes":43200,"resets_at":%s}}}}' "$1" "$2"
    }
    codex_team_usage() {
        printf '{"payload":{"rate_limits":{"plan_type":"team","primary":{"used_percent":%s,"window_minutes":300,"resets_at":%s},"secondary":{"used_percent":%s,"window_minutes":10080,"resets_at":%s}}}}' "${3:-12}" "$1" "${4:-2}" "$2"
    }
    ROLLOUT=sessions/2026/12/01/rollout.jsonl
    for root in .codex codex2 codex3; do
        mkdir -p "$USAGE/$root/${ROLLOUT%/*}"
        printf '{"access_token":"fixture"}\n' > "$USAGE/$root/auth.json"
    done
    cat > "$WORK/data-usage-codex/settings.json" <<JSON
{"profiles":[{"id":"chatgpt1","agent":"codex","use_default_auth":true},{"id":"chatgpt2","agent":"codex","config_dir":"$USAGE/codex2"},{"id":"chatgpt3","agent":"codex","config_dir":"$USAGE/codex3"}],
 "presets":[{"id":"codex","name":"Codex","agent":"codex","command":"$USAGE/bin/codex 180"}],"integrations":{"codex":"off"},"browser_agents":false}
JSON
    NOW=$(date +%s)
    codex_usage 24 "$((NOW + 200000))" > "$USAGE/.codex/$ROLLOUT"
    codex_usage 69 "$((NOW + 180000))" > "$USAGE/codex2/$ROLLOUT"
    codex_usage 96 "$((NOW + 110000))" > "$USAGE/codex3/$ROLLOUT"
    TERNARYCODE_AGENT_HOME="$USAGE" run usage-codex 65 "sleep 1000;; action add-project $P1;; sleep 1000;; keys $USAGE/bin/codex 180\\r;; wait-agent codex;; wait-shown usage-peak:chatgpt1:24;; expect-shown usage-window:chatgpt1:30d;; expect-hidden usage-window:chatgpt1:5h;; click usage-meter;; wait-shown usage-selected:chatgpt1;; wait-shown usage-profile:chatgpt2;; wait-shown usage-profile:chatgpt3;; expect-hidden usage-action:chatgpt2;; expect-hidden usage-action:chatgpt3;; shot e2e-usage-codex;; write-file $USAGE/.codex/$ROLLOUT $(codex_team_usage $((NOW + 14400)) $((NOW + 604800)));; wait-shown usage-peak:chatgpt1:12;; expect-shown usage-window:chatgpt1:5h;; expect-shown usage-window:chatgpt1:Wk;; shot e2e-usage-codex-team;; write-file $USAGE/.codex/$ROLLOUT $(codex_usage 100 $((NOW - 1)));; wait-hidden usage-peak:chatgpt1:12;; expect-hidden usage-peak:chatgpt1:0;; expect-hidden usage-peak:chatgpt1:100;; write-file $USAGE/.codex/$ROLLOUT $(codex_usage 0 $((NOW + 86400)));; wait-shown usage-peak:chatgpt1:0;; write-file $USAGE/.codex/auth.json {};; wait-hidden usage-peak:chatgpt1:0;; wait-shown usage-profile:chatgpt1;; expect-hidden usage-action:chatgpt1;; key esc;; sleep 300;; key ctrl+c;; wait-shown usage-focus:none;; quit"

    # Keep the native turn active while the account-wide usage changes. A
    # quota sample or stale CLI hook must not interrupt another tab's turn.
    cp "$ROOT/scripts/e2e-native-chat.py" "$USAGE/native/codex"
    chmod +x "$USAGE/native/codex"
    for scenario in usage-auto usage-auto-enable usage-auto-weekly usage-auto-monthly usage-auto-hook usage-auto-credits usage-auto-draft; do
        auto="$USAGE/$scenario/native-accounts"
        mkdir -p "$WORK/data-$scenario" "$auto/one/${ROLLOUT%/*}" "$auto/two"
        for id in one two; do printf '{"access_token":"fixture"}\n' > "$auto/$id/auth.json"; done
        mode=auto
        enable=""
        if [ "$scenario" = usage-auto-enable ]; then
            mode=manual
            enable="wait-chat-state idle;; expect-chat-profile chatgpt2;; click usage-meter;; wait-shown usage-auto-off;; expect-hidden auto-switch;; key esc;; set-failover auto;; "
        fi
        cat > "$WORK/data-$scenario/settings.json" <<JSON
{"profiles":[{"id":"chatgpt2","agent":"codex","config_dir":"$auto/one","fallback_order":1},{"id":"chatgpt3","agent":"codex","config_dir":"$auto/two","fallback_order":2}],
 "presets":[{"id":"codex","name":"Codex","agent":"codex","command":"$USAGE/native/codex"}],"integrations":{"codex":"off"},"browser_agents":false,"failover":{"mode":"$mode","cross_provider":false}}
JSON
        codex_team_usage "$((NOW + 14400))" "$((NOW + 604800))" > "$auto/one/$ROLLOUT"
        touch "$auto/one/hold-turn"
        peak=100
        trigger="write-file $auto/one/$ROLLOUT $(codex_team_usage $((NOW + 14400)) $((NOW + 604800)) 100)"
        verify=""
        case "$scenario" in
            usage-auto-weekly) trigger="write-file $auto/one/$ROLLOUT $(codex_team_usage $((NOW + 14400)) $((NOW + 604800)) 12 100)" ;;
            usage-auto-monthly) trigger="write-file $auto/one/$ROLLOUT $(codex_usage 100 $((NOW + 200000)))" ;;
            usage-auto-hook) peak=12; trigger="hook . codex StopFailure failure Your workspace is out of credits. Please refill.;; sleep 500" ;;
            usage-auto-credits) peak=12; trigger="sleep 500" ;;
            usage-auto-draft) trigger="click chat-composer;; keys unsent draft;; $trigger"; verify="expect-chat-composer unsent draft;; " ;;
        esac
        start_auto="sleep 1000;; action add-project $P1;; sleep 1200;; action run-agent codex;; wait-chat-ready;; expect-native-chat codex;; wait-shown usage-peak:chatgpt2:12;; chat-send continue work;; wait-chat-state running"
        check_auto="wait-shown usage-peak:chatgpt2:$peak;; expect-chat-profile chatgpt2;; wait-chat-state running;; write-file $auto/one/finish-turn now"
        resume_auto="wait-chat-failover chatgpt2 chatgpt3;; wait-chat-ready;; wait-chat-reply Resumed on two;; expect-native-chat codex 11111111-2222-3333-4444-555555555555;; expect-chat-settings model=gpt-6.3-astra effort=high;; expect-chat-profile chatgpt3"
        TERNARYCODE_AGENT_HOME="$auto" run "$scenario" 60 "$start_auto;; $trigger;; $check_auto;; ${enable}$resume_auto;; ${verify}quit"
    done

    cat > "$WORK/data-usage-antigravity/settings.json" <<JSON
{"profiles":[{"id":"agy1","agent":"antigravity","use_default_auth":true,"cached_email":"one@example.test"},{"id":"agy2","agent":"antigravity","use_default_auth":true,"cached_email":"two@example.test"}],
 "agy_active_account":"agy1","agy_saved_profiles":["agy1","agy2"],"presets":[{"id":"antigravity","name":"Antigravity","agent":"antigravity","command":"$USAGE/bin/agy 180"}],"browser_agents":false}
JSON
    echo '{"fixture":1}' > "$WORK/keyring/gemini__antigravity.bin"
    echo '{"fixture":2}' > "$WORK/keyring/com.ternarycode.agy-accounts__agy2.bin"
    echo '{}' > "$USAGE/.gemini/antigravity-cli/settings.json"
    agy_usage() {
        printf '{"groups":[{"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":%s},{"window":"weekly","remaining_fraction":0.97}]},{"name":"Claude and GPT models","buckets":[{"window":"5h","remaining_fraction":0.98}]}]}' "$1"
    }
    agy_usage 0.89 > "$USAGE/agy1.usage.json"
    agy_usage 0.27 > "$USAGE/agy2.usage.json"
    TERNARYCODE_AGENT_HOME="$USAGE" run usage-antigravity 90 "sleep 1000;; action add-project $P1;; sleep 1000;; keys $USAGE/bin/agy 180\\r;; wait-agent antigravity;; wait-shown usage-peak:agy1:11;; expect-shown usage-window:agy1:5h;; expect-shown usage-window:agy1:Wk;; action new-tab;; wait-tabs 0:2 1:3;; wait-shown usage-focus:none;; click usage-meter;; wait-shown usage-profile:agy2;; expect-hidden usage-action:agy2;; key esc;; action agy-switch agy2;; wait-agy-synced agy2;; keys $USAGE/bin/agy 180\\r;; wait-agent antigravity;; wait-shown usage-peak:agy2:73;; click tab:0;; wait-shown usage-focus:agy1;; expect-hidden usage-peak:agy1:11;; click usage-meter;; wait-shown usage-selected:agy1;; shot e2e-usage-agy-saved;; key esc;; sleep 300;; click tab:1;; wait-shown usage-peak:agy2:73;; click usage-meter;; wait-shown usage-selected:agy2;; write-file $USAGE/agy2.usage.json {};; click usage-refresh;; wait-shown usage-sync-failed:agy2;; expect-hidden usage-peak:agy2:73;; write-file $USAGE/agy2.usage.json $(agy_usage 0.12);; click usage-refresh;; wait-shown usage-peak:agy2:88;; expect-hidden usage-sync-failed:agy2;; key esc;; sleep 300;; click tab:0;; wait-shown usage-focus:agy1;; expect-hidden usage-peak:agy1:11;; restart-in-place;; sleep 2300;; wait-shown usage-focus:agy1;; expect-hidden usage-peak:agy1:11;; wait-agy-synced agy2;; click tab:1;; wait-shown usage-peak:agy2:88;; quit"

    # Edits must not move an open tab to an unrelated login, even when the vault rejects
    # a rename or delete. A directory instead of a file simulates a failed vault deletion.
    mkdir -p "$WORK/data-usage-manage" "$WORK/keyring/com.ternarycode.agy-accounts__locked.bin"
    cat > "$WORK/data-usage-manage/settings.json" <<JSON
{"profiles":[{"id":"one","agent":"antigravity","use_default_auth":true,"fallback_order":1},{"id":"spare","agent":"antigravity","use_default_auth":true,"fallback_order":2},{"id":"locked","agent":"antigravity","use_default_auth":true,"fallback_order":3}],
 "agy_active_account":"one","agy_saved_profiles":["one","spare","locked"],"browser_agents":false}
JSON
    agy_usage 0.54 > "$USAGE/one.usage.json"
    agy_usage 0.54 > "$USAGE/renamed.usage.json"
    for slot in one spare occupied; do
        printf '{"fixture":"%s"}\n' "$slot" > "$WORK/keyring/com.ternarycode.agy-accounts__${slot}.bin"
    done
    RENAME="click profile-more:one;; wait-shown profile-edit:one;; expect-hidden profile-remove:one;; click profile-edit:one;; wait-shown profile-id-field;; click profile-id-field;; key cmd+a"
    MANAGE="sleep 1000;; action add-project $P1;; sleep 1000;; keys $USAGE/bin/agy 180\\r;; wait-agent antigravity;; wait-shown usage-peak:one:46;; action profiles;; wait-shown settings-body;; wait-shown profile-more:one;; sleep 400"
    MANAGE+=";; $RENAME;; keys occupied;; click profile-save;; wait-toast already saved under occupied;; wait-agy-synced one;; expect-agy-profile one active=true saved=true groups=2;; expect-hidden profile-more:occupied"
    MANAGE+=";; $RENAME;; keys renamed;; click profile-save;; wait-agy-synced renamed;; wait-shown profile-more:renamed;; expect-hidden profile-more:one;; expect-agy-profile renamed active=true saved=true groups=2"
    MANAGE+=";; click profile-more:locked;; wait-shown profile-remove:locked;; click profile-remove:locked;; wait-shown profile-delete:locked;; click profile-delete:locked;; wait-toast Dev keyring delete failed;; expect-agy-profile locked saved=true active=false"
    MANAGE+=";; click profile-more:spare;; wait-shown profile-remove:spare;; click profile-remove:spare;; wait-shown profile-delete:spare;; click profile-delete:spare;; wait-hidden profile-more:spare;; key esc;; wait-shown usage-peak:renamed:46;; restart-in-place;; sleep 2200;; wait-shown usage-peak:renamed:46;; expect-agy-profile renamed active=true saved=true groups=2;; quit"
    TERNARYCODE_AGENT_HOME="$USAGE" run usage-manage 90 "$MANAGE"

    mkdir -p "$WORK/data-usage-switch"
    cat > "$WORK/data-usage-switch/settings.json" <<JSON
{"profiles":[{"id":"first","agent":"antigravity","use_default_auth":true},{"id":"second","agent":"antigravity","use_default_auth":true}],
 "agy_active_account":"first","agy_saved_profiles":["first","second"],"presets":[{"id":"antigravity","name":"Antigravity","agent":"antigravity","command":"$USAGE/native/agy"}],"browser_agents":false}
JSON
    agy_usage 0.68 > "$USAGE/first.usage.json"
    agy_usage 0.17 > "$USAGE/second.usage.json"
    echo '{"fixture":1}' > "$WORK/keyring/gemini__antigravity.bin"
    CHANGE="action set-pane-profile second"
    agy_start="sleep 1000;; action add-project $P1;; sleep 1000;; action run antigravity;; wait-chat-ready;; chat-send start session;; wait-chat-reply AGY-FIRST;; wait-shown usage-peak:first:32;; click chat-composer;; keys agy-unsent;; expect-chat-composer agy-unsent"
    missing_login="$CHANGE;; wait-toast was not found;; wait-agy-synced first;; expect-shown usage-peak:first:32;; expect-native-chat antigravity test-agy;; expect-chat-composer agy-unsent"
    swap_agy="write-file $WORK/keyring/com.ternarycode.agy-accounts__second.bin {\"fixture\":2};; $CHANGE;; wait-agy-synced second;; wait-shown usage-peak:second:83;; wait-chat-ready;; expect-native-chat antigravity test-agy;; expect-chat-composer agy-unsent"
    TERNARYCODE_DEV_CHAT_BIN="$USAGE/native" TERNARYCODE_AGENT_HOME="$USAGE" run usage-switch 85 "$agy_start;; $missing_login;; $swap_agy;; expect-shown usage-focus:second;; expect-agy-profile first active=false saved=true groups=2;; expect-agy-profile second active=true saved=true groups=2;; stale-usage second;; sleep 300;; expect-shown usage-peak:second:83;; expect-agy-profile second groups=2;; wait-tabs 0:2 1:3;; quit"

    run usage-last-tab 55 "sleep 1000;; action add-project $P1;; sleep 1200;; wait-tabs 0:2;; click tab-close:0;; wait-tabs 0:3;; wait-shown usage-focus:none;; expect-project alpha;; sleep 1000;; keys echo fresh-shell-ok\\r;; wait-screen fresh-shell-ok;; action split-right;; wait-tabs 0:3,4;; sleep 1000;; keys $WORK/bin/claude 90\\r;; wait-agent claude;; click tab-close:0;; wait-shown dialog-ok;; expect-dialog open;; key esc;; wait-hidden dialog-ok;; expect-dialog closed;; wait-tabs 0:3,4;; click tab-close:0;; wait-shown dialog-ok;; click dialog-ok;; wait-tabs 0:5;; wait-shown usage-focus:none;; click new-tab;; wait-tabs 0:5 1:6;; quit"

    # An idle Codex profile has no rollout. Read its quota with its own home,
    # then refresh it without changing the foreground account.
    USAGE="$WORK/usage-live"
    mkdir -p "$WORK/data-usage-live" "$USAGE/quota-test" "$USAGE/bin"
    ln -s /bin/sleep "$USAGE/bin/codex"
    cat > "$USAGE/quota-test/codex" <<'SH'
#!/bin/sh
[ "$1" = app-server ] || exit 1
read -r init
echo '{"id":1,"result":{}}'
read -r initialized
read -r request
case "$request" in *account/rateLimits/read*) cat "$CODEX_HOME/limits.json" ;; esac
SH
    chmod +x "$USAGE/quota-test/codex"
    cat > "$WORK/data-usage-live/settings.json" <<JSON
{"profiles":[{"id":"chatgpt1","agent":"codex","use_default_auth":true},{"id":"chatgpt2","agent":"codex","config_dir":"$USAGE/codex2"},{"id":"chatgpt3","agent":"codex","config_dir":"$USAGE/codex3"}],
 "presets":[{"id":"codex","name":"Codex","agent":"codex","command":"$USAGE/quota-test/codex"}],"integrations":{"codex":"off"},"browser_agents":false}
JSON
    live_limits() { printf '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":%s,"windowDurationMins":300}}}}' "$1"; }
    for root in .codex codex2 codex3; do
        mkdir -p "$USAGE/$root"
        printf '{"access_token":"fixture"}\n' > "$USAGE/$root/auth.json"
    done
    live_limits 11 > "$USAGE/.codex/limits.json"
    live_limits 22 > "$USAGE/codex2/limits.json"
    echo '{"id":2,"error":{"code":-1}}' > "$USAGE/codex3/limits.json"
    TERNARYCODE_AGENT_HOME="$USAGE" run usage-live 60 "sleep 1000;; action add-project $P1;; sleep 1000;; keys $USAGE/bin/codex 180\\r;; wait-agent codex;; wait-shown usage-peak:chatgpt1:11;; click usage-meter;; wait-shown usage-selected:chatgpt1;; wait-shown usage-row:chatgpt2:22;; expect-hidden usage-row:chatgpt3:0;; write-file $USAGE/codex2/limits.json $(live_limits 46);; write-file $USAGE/codex3/limits.json $(live_limits 33);; wait-shown usage-refresh;; click usage-refresh;; wait-shown usage-row:chatgpt2:46;; wait-shown usage-row:chatgpt3:33;; expect-shown usage-selected:chatgpt1;; expect-shown usage-peak:chatgpt1:11;; quit"
fi

# A manual pause followed by enabling Auto must carry the transcript from Claude to Codex.
monitor="$WORK/data-ade-profiles-monitor"
mkdir -p "$monitor" "$WORK/monitor" "$TERNARYCODE_AGENT_HOME/.codex"
for cli in claude codex agy; do
    cp "$ROOT/scripts/e2e-native-chat.py" "$WORK/monitor/$cli"
    chmod +x "$WORK/monitor/$cli"
done
printf '{"access_token":"fixture"}\n' > "$TERNARYCODE_AGENT_HOME/.codex/auth.json"
cat > "$monitor/settings.json" <<JSON
{"presets":[{"id":"claude","name":"Claude Code","agent":"claude","command":"$WORK/monitor/claude"},
 {"id":"codex","name":"Codex","agent":"codex","command":"$WORK/monitor/codex"},
 {"id":"antigravity","name":"Antigravity CLI","agent":"antigravity","command":"$WORK/monitor/agy"}]}
JSON
paused="sleep 1000;; action add-project $P1;; sleep 1200;; set-failover manual;; action run-agent claude;; wait-chat-ready;; expect-native-chat claude;; chat-send handoff-marker;; wait-chat-state running;; wait-chat-state idle;; expect-chat-profile claude1;; shot e2e-ade-failover"
transfer="set-failover auto;; wait-chat-failover claude1 chatgpt1;; wait-file $monitor/handoffs/pane-3.md;; wait-chat-reply Handoff received;; expect-native-chat codex;; wait-shown usage-focus:chatgpt1;; hook 3 claude SessionEnd;; sleep 200;; expect-shown usage-focus:chatgpt1"
TERNARYCODE_DEV_CHAT_BIN="$WORK/monitor" run ade-profiles-monitor 60 "$paused;; $transfer;; action profiles;; sleep 600;; expect-dialog open;; expect-shown settings-body;; shot e2e-ade-profiles;; scroll settings-body@0.5,0.5 -260;; sleep 300;; click profiles-add;; sleep 400;; expect-shown profile-editor-modal;; shot e2e-ade-account-popup;; key esc;; sleep 400;; expect-hidden profile-editor-modal;; expect-dialog open;; key esc;; sleep 500;; expect-dialog closed;; action monitor;; sleep 600;; expect-dialog open;; key esc;; sleep 500;; expect-dialog closed;; wait-shown usage-meter;; click usage-meter;; sleep 400;; expect-shown monitor-popover;; expect-shown usage-selected:chatgpt1;; shot e2e-ade-popover;; click usage-meter;; sleep 300;; expect-hidden monitor-popover;; quit"

source "$ROOT/scripts/e2e-failover.sh"

# 4. Phone Pairing view, QR code rendering, and real Mobile Companion HTTP/SSE/Input API handshake.
PAIRPORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
mkdir -p "$WORK/data-ade-pairing"
printf '{"companion":{"port":%s}}\n' "$PAIRPORT" > "$WORK/data-ade-pairing/settings.json"
PAIR_INFO="$WORK/pair-info.json"
PAIR_CHECK="$WORK/pair-check.py"
cat > "$PAIR_CHECK" <<'PY'
import json, sys, time, urllib.request, urllib.error
info_path = sys.argv[1]
for _ in range(40):
    try:
        with open(info_path) as f:
            info = json.load(f)
        break
    except Exception:
        time.sleep(0.25)
else:
    sys.exit("pair info missing")
base = f"http://127.0.0.1:{info['port']}"
html = urllib.request.urlopen(base + "/").read().decode()
assert "TernaryCode Companion" in html, "companion HTML missing"
# Unauthorized state request must fail with 401.
try:
    urllib.request.urlopen(base + "/api/state")
    sys.exit("expected 401")
except urllib.error.HTTPError as e:
    assert e.code == 401, f"got {e.code}"
# Bad pairing token must fail with 403.
try:
    bad_req = urllib.request.Request(
        base + "/api/pair",
        data=json.dumps({"token": "XXXX-YYYY-ZZZZ", "device_name": "Bad Phone"}).encode(),
        headers={"Content-Type": "application/json"},
    )
    urllib.request.urlopen(bad_req)
    sys.exit("expected 403 for bad token")
except urllib.error.HTTPError as e:
    assert e.code == 403, f"expected 403, got {e.code}"
# Pair with real pairing token.
req = urllib.request.Request(
    base + "/api/pair",
    data=json.dumps({"token": info["token"], "device_name": "E2E iPhone"}).encode(),
    headers={"Content-Type": "application/json"},
)
paired = json.loads(urllib.request.urlopen(req).read().decode())
bearer = paired["device_token"]
assert bearer and paired["device_id"], "missing device_token"
# Authorized state request returns projects + profiles.
req = urllib.request.Request(base + "/api/state", headers={"Authorization": f"Bearer {bearer}"})
state = json.loads(urllib.request.urlopen(req).read().decode())
assert len(state["profiles"]) >= 2, f"expected profiles, got {state}"
assert any(p["name"] == "alpha" for p in state["projects"]), f"expected alpha project, got {state}"
# SSE /api/events streams initial JSON snapshot.
sse_req = urllib.request.Request(base + f"/api/events?token={bearer}")
with urllib.request.urlopen(sse_req, timeout=5) as resp:
    line = resp.readline().decode()
    assert line.startswith("data: "), f"unexpected SSE line: {line!r}"
    snap = json.loads(line[6:])
    assert any(p["name"] == "alpha" for p in snap["projects"])
# Remote /api/pane/2/input sends real text into pane 2 (and bad action returns 400).
try:
    bad_inp = urllib.request.Request(
        base + "/api/pane/2/input",
        data=json.dumps({"action": "invalid_action"}).encode(),
        headers={"Authorization": f"Bearer {bearer}", "Content-Type": "application/json"},
    )
    urllib.request.urlopen(bad_inp)
    sys.exit("expected 400 for invalid action")
except urllib.error.HTTPError as e:
    assert e.code == 400, f"expected 400, got {e.code}"
inp = urllib.request.Request(
    base + "/api/pane/2/input",
    data=json.dumps({"text": "echo companion-lan-ok", "enter": True}).encode(),
    headers={"Authorization": f"Bearer {bearer}", "Content-Type": "application/json"},
)
res = json.loads(urllib.request.urlopen(inp).read().decode())
assert res.get("ok") is True, f"input failed: {res}"
open(info_path + ".ok", "w").write("PASS\n")
PY
run ade-pairing 60 "sleep 1000;; action add-project $P1;; sleep 1000;; action pairing;; sleep 600;; expect-dialog open;; action toggle-companion;; sleep 1000;; expect-shown pairing-qr;; expect-shown pairing-endpoint;; expect-companion-url $PAIR_INFO;; spawn python3 $PAIR_CHECK $PAIR_INFO;; sleep 2500;; expect-file $PAIR_INFO.ok PASS;; shot e2e-ade-pairing;; key esc;; sleep 400;; wait-screen companion-lan-ok;; action pairing;; sleep 400;; action toggle-companion;; sleep 500;; quit"

# 5. Live Cloudflare Relay Remote Access E2E: seeds stale `{enabled:false, relay_enabled:true}` to
#    verify startup healing & disabled subordinate Remote access switch, turns on Companion server,
#    enables Remote access via real UI switch click, verifies wss:// Connected + live Cloudflare
#    Worker/DO HTTP proxy + terminal input, then turns off Companion server and verifies Remote
#    access cascades cleanly to OFF (never stays ON while status says Off).
RELAYPORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
mkdir -p "$WORK/data-ade-relay-remote"
printf '{"companion":{"port":%s,"enabled":false,"relay_enabled":true}}\n' "$RELAYPORT" > "$WORK/data-ade-relay-remote/settings.json"
RELAY_INFO="$WORK/relay-info.json"
RELAY_CHECK="$WORK/relay-check.py"
cat > "$RELAY_CHECK" <<'PY'
import json, sys, time, urllib.request, urllib.error
info_path = sys.argv[1]
for _ in range(40):
    try:
        with open(info_path) as f:
            info = json.load(f)
        break
    except Exception:
        time.sleep(0.25)
else:
    sys.exit("relay info missing")
relay = info.get("relay_endpoint") or ""
assert relay.startswith("https://ternarycode-relay."), f"unexpected relay_endpoint: {relay!r}"
assert info["url"].startswith(relay), f"pairing URL should use relay: {info['url']!r}"
UA = {"User-Agent": "TernaryCode-E2E/1.0"}
def mkreq(url, data=None, headers=None):
    h = dict(UA)
    if headers:
        h.update(headers)
    return urllib.request.Request(url, data=data, headers=h)
# Fetch Companion Web UI through live Cloudflare Relay.
html = urllib.request.urlopen(mkreq(relay + "/"), timeout=15).read().decode()
assert "TernaryCode Companion" in html, "relay HTML missing"
# Unauthorized state request through relay must fail with 401.
try:
    urllib.request.urlopen(mkreq(relay + "/api/state"), timeout=15)
    sys.exit("expected 401 via relay")
except urllib.error.HTTPError as e:
    assert e.code == 401, f"relay expected 401, got {e.code}"
# Pair through live Cloudflare Relay.
req = mkreq(
    relay + "/api/pair",
    data=json.dumps({"token": info["token"], "device_name": "E2E Relay Phone"}).encode(),
    headers={"Content-Type": "application/json"},
)
paired = json.loads(urllib.request.urlopen(req, timeout=15).read().decode())
bearer = paired["device_token"]
assert bearer and paired["device_id"], "missing relay device_token"
# Authorized state through live Cloudflare Relay.
req = mkreq(relay + "/api/state", headers={"Authorization": f"Bearer {bearer}"})
state = json.loads(urllib.request.urlopen(req, timeout=15).read().decode())
assert any(p["name"] == "alpha" for p in state["projects"]), f"relay state missing alpha: {state}"
# Remote input through live Cloudflare Relay into pane 2.
inp = mkreq(
    relay + "/api/pane/2/input",
    data=json.dumps({"text": "echo relay-remote-ok", "enter": True}).encode(),
    headers={"Authorization": f"Bearer {bearer}", "Content-Type": "application/json"},
)
res = json.loads(urllib.request.urlopen(inp, timeout=15).read().decode())
assert res.get("ok") is True, f"relay input failed: {res}"
open(info_path + ".ok", "w").write("PASS\n")
PY
run ade-relay-remote 85 "sleep 1000;; action add-project $P1;; sleep 1000;; action pairing;; sleep 600;; expect-dialog open;; wait-relay off;; expect-hidden pairing-qr;; shot e2e-ade-relay-off;; click companion-relay-switch;; sleep 400;; wait-relay off;; expect-hidden pairing-qr;; click companion-switch;; sleep 800;; expect-shown pairing-qr;; wait-relay off;; click companion-relay-switch;; wait-relay connected;; sleep 600;; expect-shown pairing-qr;; expect-shown pairing-endpoint;; expect-width pairing-endpoint 80 480;; expect-companion-url $RELAY_INFO;; shot e2e-ade-relay;; spawn python3 $RELAY_CHECK $RELAY_INFO;; sleep 5000;; expect-file $RELAY_INFO.ok PASS;; key esc;; sleep 400;; wait-screen relay-remote-ok;; action pairing;; sleep 500;; click companion-switch;; sleep 600;; wait-relay off;; expect-hidden pairing-qr;; shot e2e-ade-relay-cascade-off;; click companion-switch;; sleep 600;; expect-shown pairing-qr;; wait-relay off;; click companion-switch;; sleep 400;; quit"

# 6. Companion Web UI rendered in real WebKit browser: auto-pairs via ?pair=, renders all 3 tabs
#    (Live, Projects, Settings), opens Accounts & switches Dark/Light theme, sends input
#    to the real terminal pane beside it, and verifies zero broken DOM/layout state.
if [ "$(uname)" = Darwin ]; then
    WEBCOMPPORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
    mkdir -p "$WORK/data-companion-web-ui"
    printf '{"companion":{"port":%s}}\n' "$WEBCOMPPORT" > "$WORK/data-companion-web-ui/settings.json"
    open="sleep 1000;; action add-project $P1;; sleep 1300;; expect-project alpha;; expect-dialog closed;; keys echo shell-ready\\r;; wait-screen shell-ready;; action toggle-companion;; sleep 1500;; action open-companion-web;; sleep 1800;; wait-panel shown;; key esc;; wait-browser TernaryCode Companion"
    home="wait-web document.querySelectorAll('.bnav button[data-act=tab]').length === 3 => true;; wait-web document.getElementById('p-code') === null => true;; web-shot web-projects"
    shell="web-click document.querySelector('[data-act=open-spawn]');; sleep 300;; web-click document.querySelector('[data-act=choose][data-id=shell]');; web-click document.querySelector('[data-act=spawn]');; wait-web !!document.getElementById('term-body') => true;; web-shot e2e-companion-web-live;; web-click document.querySelector('[data-act=back]')"
    tabs="web-click document.querySelector('[data-tab=settings]');; wait-web document.querySelector('[data-tab=settings]').classList.contains('on') => true;; web-click document.querySelector('[data-act=accounts]');; wait-web !!document.querySelector('.sheet-accounts') => true;; web-click document.querySelector('[data-act=close-settings]')"
    themes="web-click document.querySelector('[data-act=theme][data-id=light]');; wait-web document.documentElement.dataset.theme => \"light\";; sleep 300;; web-shot e2e-companion-web-light;; web-click document.querySelector('[data-act=theme][data-id=dark]');; wait-web document.documentElement.dataset.theme => \"dark\""
    send="web-click document.querySelector('[data-tab=projects]');; web-click [...document.querySelectorAll('[data-act=focus]')].find(b=>b.innerText.includes('Shell'));; wait-web !!document.getElementById('prompt-input') => true;; web-log (()=>{const e=document.querySelector('textarea'); e.value='echo web-ui-sent-ok'; e.dispatchEvent(new Event('input',{bubbles:true})); document.querySelector('[data-act=send-prompt]').click(); return true;})()"
    run companion-web-ui 75 "$open;; $home;; $shell;; $tabs;; $themes;; $send;; wait-screen web-ui-sent-ok;; action toggle-companion;; sleep 400;; quit"
fi

# 7. Resumed Antigravity session rate-limit suppression + live divider drag zero-flicker check:
#    - Runs a real foreground mock `agy --conversation conv-e2e-1` process so `check_foreground`
#      recognizes `AgentKind::Antigravity` and `is_resume_argv`!
#    - Replayed historical quota error must NOT trigger usage-limit banner,
#    - Dragging split divider back and forth keeps banner hidden,
#    - PreInvocation + normal output keeps historical error suppressed,
#    - Genuinely new rate-limit error on the new turn DOES show banner,
#    - Dismissing banner + dragging divider wider/narrower never flickers banner back.
cat > "$WORK/bin/agy" <<'SH'
#!/bin/sh
printf 'Individual quota reached. Resets in 3h23m50s.\n> '
while [ ! -f "$AGY_SIG_WORK" ]; do sleep 0.1; done
printf 'Working on fresh account...\n'
while [ ! -f "$AGY_SIG_LIMIT" ]; do sleep 0.1; done
printf 'Individual quota reached. Resets in 4h59m00s.\n> '
sleep 30
SH
chmod +x "$WORK/bin/agy"
D_DRAG_R='mouse down divider:0@0.5,0.5;; sleep 100;; mouse drag divider:0@'
D_UP_R=',0.5;; sleep 150;; mouse up divider:0@0.5,0.5;; sleep 600'
run ade-resumed-limit-and-resize 80 "sleep 1000;; action add-project $P1;; sleep 1200;; keys AGY_SIG_WORK=$WORK/agy-work AGY_SIG_LIMIT=$WORK/agy-limit $WORK/bin/agy --conversation conv-e2e-1\\r;; wait-screen Individual quota reached;; wait-agent antigravity;; hook 2 antigravity SessionStart;; sleep 2200;; expect-hidden rate-limit-banner:2;; action split-right;; sleep 800;; wait-tabs 0:2,3;; ${D_DRAG_R}-15${D_UP_R};; ${D_DRAG_R}15${D_UP_R};; sleep 1800;; expect-hidden rate-limit-banner:2;; focus-pane 0;; sleep 300;; hook 2 antigravity PreInvocation;; write-file $WORK/agy-work go;; wait-screen Working on fresh account;; sleep 2000;; expect-hidden rate-limit-banner:2;; write-file $WORK/agy-limit go;; wait-screen 4h59m00s;; wait-shown rate-limit-banner:2;; shot e2e-ade-limit-new-turn;; action dismiss-rate-limit;; sleep 500;; expect-hidden rate-limit-banner:2;; ${D_DRAG_R}-18${D_UP_R};; ${D_DRAG_R}18${D_UP_R};; sleep 2000;; expect-hidden rate-limit-banner:2;; key ctrl+c;; quit"

# 8. All Settings pages smoke check: every single tab renders cleanly with zero panics.
run settings-all-pages 60 "sleep 1000;; action add-project $P1;; sleep 1000;; action settings;; sleep 400;; expect-dialog open;; click settings:General;; sleep 200;; click settings:Appearance;; sleep 200;; click settings:Terminal;; sleep 200;; click settings:Agents;; sleep 200;; click settings:Accounts;; sleep 300;; click settings:Browser;; sleep 200;; click settings:Editor;; sleep 200;; click settings:Notifications;; sleep 200;; click settings:Phone;; sleep 200;; click settings:Updates;; sleep 200;; click settings:About;; sleep 200;; shot e2e-settings-about;; key esc;; sleep 300;; expect-dialog closed;; quit"

# 9. Automations full end-to-end suite (with no automation yet, New automation is the empty
#    state's button; the top bar has it once there is one):
#    - Sidebar nav + empty state + starter templates + NL prompt draft parser
#    - Real isolated Git worktree execution that modifies a file -> NeedsReview, diff stats, main repo untouched,
#      Review diff, Open in Focus, Mark reviewed -> Clean
#    - Real isolated Git worktree clean run stays quiet.
#    - A failed run can be marked reviewed from Automations.
#    - Live Stop on long-running command -> Cancelled
#    - Config tab, Edit modal, Pause/Resume toggle, Filter pills, Delete confirm, and restart persistence
AUTO_REPO="$WORK/auto-repo"
mkdir -p "$AUTO_REPO"
(cd "$AUTO_REPO" && git init -q -b main && printf 'keep\n' > keep.txt && printf 'line 1\nline 2\n' > edit.txt && git add -A && git -c user.name=t -c user.email=t@t commit -qm init)
mkdir -p "$WORK/data-automations-narrow"
printf '{"window":[20,50,780,590]}\n' > "$WORK/data-automations-narrow/settings.json"
run automations-narrow 40 "sleep 1000;; action add-project $AUTO_REPO;; sleep 1100;; click nav:automations;; sleep 350;; click auto-empty-new;; wait-shown auto-modal;; sleep 300;; expect-width auto-modal 690 755;; expect-shown auto-modal-save;; shot e2e-auto-narrow;; scroll auto-modal-scroll -700;; sleep 400;; expect-shown auto-modal-save;; shot e2e-auto-narrow-scroll;; click auto-modal-cancel;; wait-hidden auto-modal;; quit"

# The actual CLI must get the selected account, model and effort on both execution paths.
# Return a model only for the pinned account, so querying the foreground profile would fail.
if [ -z "$ONLY" ] || [[ "automations-model" == *"$ONLY"* ]]; then
    MODEL_HOME="$WORK/automation-cli"
    mkdir -p "$WORK/data-automations-model" "$MODEL_HOME"/{primary,second}
    for account in primary second; do echo '{"access_token":"fixture"}' > "$MODEL_HOME/$account/auth.json"; done
    mkdir -p "$MODEL_HOME/native"
    cp "$ROOT/scripts/e2e-native-chat.py" "$MODEL_HOME/native/codex"
    cat > "$MODEL_HOME/codex" <<'SH'
#!/bin/sh
[ "${CODEX_HOME##*/}" = second ] || exit 1
if [ "$1" = debug ] && [ "$2" = models ]; then
    echo '{"models":[{"slug":"fixture-model","display_name":"Fixture Model","supported_reasoning_levels":[{"effort":"high"}]},{"slug":"hidden","visibility":"hide"}]}'
    exit 0
fi
case " $* " in
    *" app-server "*) exec python3 "$(dirname "$0")/native/codex" "$@" ;;
    *" --model fixture-model -c model_reasoning_effort=high "*) ;;
    *) exit 2 ;;
esac
case " $* " in
    *" exec "*) echo background >> "$CODEX_HOME/result" ;;
    *) exit 3 ;;
esac
echo FINISHED
SH
    chmod +x "$MODEL_HOME/codex"
    cat > "$WORK/data-automations-model/settings.json" <<JSON
{"profiles":[{"id":"primary","agent":"codex","config_dir":"$MODEL_HOME/primary","fallback_order":1},{"id":"second","agent":"codex","config_dir":"$MODEL_HOME/second","fallback_order":2}],
 "presets":[{"id":"codex","name":"Codex","agent":"codex","command":"$MODEL_HOME/codex"}],"integrations":{"codex":"off"},"browser_agents":false}
JSON
    TERNARYCODE_AGENT_HOME="$MODEL_HOME" run automations-model 90 "sleep 1000;; action add-project $AUTO_REPO;; sleep 1200;; click nav:automations;; sleep 400;; click auto-empty-new;; wait-shown auto-modal;; sleep 300;; click auto-field-name;; keys Model test;; click auto-agent:shell;; sleep 250;; expect-hidden run-model;; click auto-agent:codex;; wait-shown run-model;; click select:auto-acc-sel;; wait-shown select-opt:auto-acc-sel:2;; click select-opt:auto-acc-sel:2;; sleep 300;; click run-model;; wait-shown run-model:fixture-model;; expect-hidden run-model:hidden;; shot e2e-auto-models;; click run-model:fixture-model;; wait-shown select:run-effort;; click select:run-effort;; wait-shown select-opt:run-effort:1;; click select-opt:run-effort:1;; sleep 250;; click auto-field-prompt;; keys Check this project;; click auto-ws:project;; sleep 300;; shot e2e-auto-selected;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation Model test|clean;; expect-file $MODEL_HOME/second/result live;; click auto-tab:config;; sleep 300;; click auto-edit;; wait-shown auto-model:fixture-model;; wait-shown select:run-effort;; sleep 200;; click auto-exec:bg;; sleep 250;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation Model test|clean;; expect-file $MODEL_HOME/second/result background;; click auto-tab:config;; sleep 250;; click auto-edit;; wait-shown auto-model:fixture-model;; sleep 250;; click auto-agent:claude;; wait-hidden auto-model:fixture-model;; expect-hidden select:run-effort;; click auto-modal-cancel;; quit"
fi

run automations-full 120 "sleep 1000;; action add-project $AUTO_REPO;; sleep 1200;; click nav:automations;; sleep 400;; expect-view automations;; expect-shown automations;; expect-shown auto-empty-new;; expect-shown auto-template:0;; shot e2e-automations-empty;; click auto-template:0;; wait-shown auto-modal;; shot e2e-automations-modal;; click auto-modal-mode:nl;; sleep 250;; click auto-nl-input;; sleep 150;; keys Every weekday at 09:00 check open PRs in a worktree using claude;; sleep 150;; click auto-nl-apply;; sleep 250;; wait-shown auto-field-name;; shot e2e-automations-nl-parsed;; click auto-modal-cancel;; wait-hidden auto-modal;; expect-automation-count 0;; click auto-empty-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Worktree Fixer;; sleep 100;; click auto-agent:shell;; sleep 150;; scroll auto-modal-scroll -120;; sleep 150;; click auto-field-prompt;; sleep 100;; keys echo patched-by-auto >> edit.txt && echo auto-diff-ready;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; expect-automation-count 1;; wait-automation Worktree Fixer|needs-review;; expect-automation-files Worktree Fixer|1;; expect-automation-alerts 1;; expect-not-file $AUTO_REPO/edit.txt patched-by-auto;; shot e2e-automations-review;; click auto-run-review;; sleep 800;; expect-view focus;; wait-review Modified:edit.txt;; shot e2e-automations-review-diff;; click nav:automations;; sleep 400;; expect-view automations;; click auto-run-open;; sleep 500;; expect-view focus;; click nav:automations;; sleep 400;; expect-view automations;; click auto-run-mark-reviewed;; sleep 300;; wait-automation Worktree Fixer|clean;; expect-automation-alerts 0;; click auto-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Quiet Audit;; sleep 100;; click auto-agent:shell;; sleep 150;; scroll auto-modal-scroll -120;; sleep 150;; click auto-field-prompt;; sleep 100;; keys echo everything-clean;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; expect-automation-count 2;; wait-automation Quiet Audit|clean;; expect-automation-files Quiet Audit|0;; expect-automation-alerts 0;; click auto-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Failing Check;; sleep 100;; click auto-agent:shell;; sleep 150;; scroll auto-modal-scroll -120;; sleep 150;; click auto-field-prompt;; sleep 100;; keys echo boom-failure >&2 && exit 1;; sleep 150;; scroll auto-modal-scroll -260;; sleep 200;; click auto-ws:project;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; expect-automation-count 3;; wait-automation Failing Check|failed;; expect-automation-alerts 1;; wait-shown auto-run-mark-reviewed;; click auto-run-mark-reviewed;; sleep 300;; expect-automation-alerts 0;; click auto-tab:config;; wait-shown auto-edit;; shot e2e-automations-config;; click auto-edit;; wait-shown auto-modal;; click auto-cadence:interval;; sleep 150;; click auto-modal-save;; wait-hidden auto-modal;; expect-automation-enabled Failing Check|false;; click auto-toggle-enabled;; sleep 250;; expect-automation-enabled Failing Check|true;; click auto-toggle-enabled;; sleep 250;; expect-automation-enabled Failing Check|false;; click auto-filter:paused;; sleep 250;; wait-shown auto-row-ix:0;; click auto-filter:all;; sleep 250;; expect-automation-selected Failing Check;; click auto-delete;; wait-shown auto-delete-confirm;; click auto-delete-confirm;; sleep 250;; expect-automation-count 2;; click auto-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Slow Job;; sleep 100;; click auto-agent:shell;; sleep 150;; scroll auto-modal-scroll -120;; sleep 150;; click auto-field-prompt;; sleep 100;; keys sleep 30;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation Slow Job|running;; wait-shown auto-stop-now;; click auto-stop-now;; wait-automation Slow Job|cancelled;; click auto-delete;; wait-shown auto-delete-confirm;; click auto-delete-confirm;; sleep 250;; expect-automation-count 2;; click auto-templates-btn;; wait-shown auto-template:0;; shot e2e-automations-templates;; quit"
if [ -d "$WORK/data-automations-full" ]; then
    cp -R "$WORK/data-automations-full" "$WORK/data-automations-persist" || exit 1
    run automations-persist 50 "sleep 1200;; click nav:automations;; sleep 400;; expect-view automations;; expect-automation-count 2;; wait-automation Worktree Fixer|clean;; expect-automation-files Worktree Fixer|1;; wait-automation Quiet Audit|clean;; shot e2e-automations-persisted;; quit"
fi

# 9b. Live Session execution mode E2E:
#     - Runs an automation in `ExecutionMode::LiveSession` inside an isolated worktree
#     - Verifies a real interactive terminal pane spawns and the project moves to `Active` in sidebar
#     - Verifies `Open live tab` jumps directly to that live tab in Focus with real output visible
#     - Verifies diff stats (`NeedsReview` + 1 changed file, main repo untouched) and `Stop` on a live sleep tab!
LIVE_REPO="$WORK/live-auto-repo"
mkdir -p "$LIVE_REPO"
(cd "$LIVE_REPO" && git init -q -b main && printf 'base\n' > app.txt && git add -A && git -c user.name=t -c user.email=t@t commit -qm init)
run automations-live 95 "sleep 1000;; action add-project $LIVE_REPO;; sleep 1200;; click nav:automations;; sleep 400;; expect-view automations;; click auto-empty-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Live Worktree Job;; sleep 100;; click auto-agent:shell;; sleep 150;; scroll auto-modal-scroll -120;; sleep 150;; click auto-field-prompt;; sleep 100;; keys echo live-patched >> app.txt && echo LIVE_SESSION_DONE_OK;; sleep 150;; scroll auto-modal-scroll -260;; sleep 200;; click auto-exec:live;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation-live-pane Live Worktree Job;; wait-automation Live Worktree Job|needs-review;; expect-automation-files Live Worktree Job|1;; expect-not-file $LIVE_REPO/app.txt live-patched;; shot e2e-automations-live-detail;; click auto-run-open;; sleep 600;; expect-view focus;; wait-screen LIVE_SESSION_DONE_OK;; shot e2e-automations-live-focus;; click nav:automations;; sleep 400;; click auto-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Live Slow Stop;; sleep 100;; click auto-agent:shell;; sleep 150;; scroll auto-modal-scroll -120;; sleep 150;; click auto-field-prompt;; sleep 100;; keys sleep 30;; sleep 150;; scroll auto-modal-scroll -260;; sleep 200;; click auto-exec:live;; sleep 150;; click auto-ws:project;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation-live-pane Live Slow Stop;; expect-automation-live-pane Live Slow Stop;; shot e2e-automations-live-running;; click auto-stop-now;; wait-automation Live Slow Stop|cancelled;; quit"

# 9c. Automation fixes (0.3.33):
#     - A live agent automation's prompt with quotes, `$`, backticks, a leading `-` and two lines
#       reaches the native Agy ACP driver unchanged as a single text block.
#     - A live shell script of several lines ends after its last line, not its first.
#     - Cancel previous on a live run: the old run ends as Cancelled (it stayed Running), the new
#       one runs. Review shows the failed automation.
#       Continue last with the Project folder (a worktree is a new folder every run).
#     - A background run past its timeout ends as Failed "Timed out" and alerts (it was recorded as
#       stopped by the user, with no alert).
ARGS_REPO="$WORK/args-auto-repo"
mkdir -p "$ARGS_REPO" "$WORK/fakeagy"
(cd "$ARGS_REPO" && git init -q -b main && printf 'base\n' > app.txt && git add -A && git -c user.name=t -c user.email=t@t commit -qm init)
AGY_ARGS="$WORK/fakeagy/prompt.txt"
cp scripts/e2e-native-chat.py "$WORK/fakeagy/agy"
chmod +x "$WORK/fakeagy/agy"
# Give the stand-in a signed-in device profile. The scheduler must not
# substitute an unconfigured login when every configured account is unavailable.
mkdir -p "$WORK/data-automations-live-args" "$WORK/fakeagy/.gemini/antigravity-cli/cache"
printf '{"onboardingComplete":true}\n' > "$WORK/fakeagy/.gemini/antigravity-cli/cache/onboarding.json"
printf '{"presets":[{"id":"antigravity","name":"Antigravity CLI","agent":"antigravity","command":"%s"}]}\n' "$WORK/fakeagy/agy" > "$WORK/data-automations-live-args/settings.json"
Q_LINE1='- Buat video "Tutorial di Remotion" pendek $HOME `whoami` '"'"'q'"'"' \x'
Q_LINE2='lalu "upload" ke fb'
TERNARYCODE_DEV_CHAT_BIN="$WORK/fakeagy" TERNARYCODE_AGENT_HOME="$WORK/fakeagy" run automations-live-args 90 "sleep 1000;; action add-project $ARGS_REPO;; sleep 1200;; click nav:automations;; sleep 400;; click auto-empty-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Quoted Prompt;; sleep 100;; click auto-agent:antigravity;; sleep 150;; scroll auto-modal-scroll -150;; sleep 150;; click auto-field-prompt;; sleep 100;; keys ${Q_LINE1}\\r${Q_LINE2};; sleep 150;; scroll auto-modal-scroll -260;; sleep 200;; click auto-ws:project;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation Quoted Prompt|clean;; click auto-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Multi Line Script;; sleep 100;; click auto-agent:shell;; sleep 150;; scroll auto-modal-scroll -120;; sleep 150;; click auto-field-prompt;; sleep 100;; keys sleep 2\\recho second-line >> app.txt && echo MULTI_LINE_DONE;; sleep 150;; scroll auto-modal-scroll -260;; sleep 200;; click auto-exec:live;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation-live-pane Multi Line Script;; wait-automation Multi Line Script|needs-review;; expect-automation-files Multi Line Script|1;; expect-not-file $ARGS_REPO/app.txt second-line;; quit"
# The prompt never crosses a shell or an argv parser.
if [ -z "$ONLY" ] || [[ "automations-live-args" == *"$ONLY"* ]]; then
    printf '%s\n%s' "$Q_LINE1" "$Q_LINE2" > "$WORK/agy-args.want"
    if cmp -s "$AGY_ARGS" "$WORK/agy-args.want"; then
        echo "ok    automations-live-args: native Agy received the exact prompt"; PASS=$((PASS + 1))
    else
        echo "FAIL  automations-live-args: ACP prompt differs"; FAIL=$((FAIL + 1))
        echo "        want: $(od -c "$WORK/agy-args.want" | head -8 | tr '\n' ' ')"
        echo "        got:  $(od -c "$AGY_ARGS" 2>/dev/null | head -8 | tr '\n' ' ')"
    fi
fi
FIX_REPO="$WORK/fix-auto-repo"
mkdir -p "$FIX_REPO"
(cd "$FIX_REPO" && git init -q -b main && printf 'base\n' > app.txt && git add -A && git -c user.name=t -c user.email=t@t commit -qm init)
run automations-fixes 120 "sleep 1000;; action add-project $FIX_REPO;; sleep 1200;; click nav:automations;; sleep 400;; click auto-empty-new;; wait-shown auto-modal;; scroll auto-modal-scroll -120;; sleep 150;; scroll auto-modal-scroll -260;; sleep 200;; click auto-session:continue;; sleep 200;; expect-automation-draft project continue;; click auto-ws:worktree;; sleep 200;; expect-automation-draft worktree fresh;; click auto-modal-cancel;; wait-hidden auto-modal;; click auto-empty-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Replace Me;; sleep 100;; click auto-agent:shell;; sleep 150;; scroll auto-modal-scroll -120;; sleep 150;; click auto-field-prompt;; sleep 100;; keys sleep 40;; sleep 150;; scroll auto-modal-scroll -260;; sleep 200;; click auto-exec:live;; sleep 150;; click auto-ws:project;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation-live-pane Replace Me;; automation-overlap Replace Me|cancel;; sleep 300;; automation-run Replace Me;; wait-automation-run Replace Me|1|cancelled;; wait-automation-live-pane Replace Me;; expect-automation-run Replace Me|0|running;; click auto-stop-now;; wait-automation Replace Me|cancelled;; expect-automation-enabled Replace Me|false;; click auto-toggle-enabled;; sleep 250;; expect-automation-enabled Replace Me|true;; click auto-toggle-enabled;; sleep 250;; expect-automation-enabled Replace Me|false;; click auto-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Hidden Fail;; sleep 100;; click auto-agent:shell;; sleep 150;; scroll auto-modal-scroll -120;; sleep 150;; click auto-field-prompt;; sleep 100;; keys echo hidden-failure >&2 && exit 1;; sleep 150;; scroll auto-modal-scroll -260;; sleep 200;; click auto-exec:bg;; sleep 150;; click auto-ws:project;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation Hidden Fail|failed;; click auto-toggle-enabled;; sleep 250;; expect-automation-enabled Hidden Fail|true;; click auto-filter:paused;; sleep 300;; expect-automation-selected Replace Me;; click auto-filter:review;; sleep 500;; sleep 500;; expect-view automations;; expect-automation-selected Hidden Fail;; quit"
TERNARYCODE_AUTO_TIMEOUT_MS=4000 run automations-timeout 60 "sleep 1000;; action add-project $FIX_REPO;; sleep 1200;; click nav:automations;; sleep 400;; click auto-empty-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Slow Timeout;; sleep 100;; click auto-agent:shell;; sleep 150;; scroll auto-modal-scroll -120;; sleep 150;; click auto-field-prompt;; sleep 100;; keys sleep 30;; sleep 150;; scroll auto-modal-scroll -260;; sleep 200;; click auto-exec:bg;; sleep 150;; click auto-ws:project;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation Slow Timeout|failed;; expect-automation-run Slow Timeout|0|failed|Timed out;; expect-automation-alerts 1;; sleep 1500;; expect-automation-run Slow Timeout|0|failed|Timed out;; quit"

# 10. Real Antigravity CLI (`agy`) automation E2E (Live Session default + Background guard!):
#     - Verifies silent exit-0 permission-denied detection (never false-green Clean)
#     - Runs a REAL `agy --prompt-interactive --dangerously-skip-permissions` Live Session inside
#       TernaryCode in an isolated worktree, verifying:
#       1) project moves to `Active` with real live terminal tab (`wait-automation-live-pane`),
#       2) `agy` executes a real command (`echo agy-live-ok > agy_ran.txt`),
#       3) `AfterAgent` hook finishes the run as `needs-review` with 1 changed file while main repo is untouched,
#       4) `Open live tab` jumps right into the real interactive `agy` TUI!
if [ "$ONLY" = "automations-agy" ] && command -v agy >/dev/null 2>&1; then
    AGY_REPO="$WORK/agy-auto-repo"
    mkdir -p "$AGY_REPO"
    (cd "$AGY_REPO" && git init -q -b main && printf 'seed\n' > README.md && git add -A && git -c user.name=t -c user.email=t@t commit -qm init)
    TERNARYCODE_DEV_WAIT=75 run automations-agy 130 "sleep 1000;; action add-project $AGY_REPO;; sleep 1200;; click nav:automations;; sleep 400;; expect-view automations;; click auto-empty-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Denied Guard;; sleep 100;; click auto-agent:shell;; sleep 150;; scroll auto-modal-scroll -120;; sleep 150;; click auto-field-prompt;; sleep 100;; keys printf 'jetski: no output produced — a tool required the \"command\" permission that headless mode cannot prompt for, so it was auto-denied.\\n';; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation Denied Guard|failed;; expect-automation-alerts 1;; click auto-delete;; wait-shown auto-delete-confirm;; click auto-delete-confirm;; sleep 250;; expect-automation-count 0;; click auto-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys Live Agy Task;; sleep 100;; click auto-agent:antigravity;; sleep 150;; scroll auto-modal-scroll -150;; sleep 150;; click auto-field-prompt;; sleep 100;; keys Run the shell command 'echo agy-live-ok > agy_ran.txt' using your command tool and reply ONLY with DONE.;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation-live-pane Live Agy Task;; expect-automation-live-pane Live Agy Task;; wait-automation Live Agy Task|needs-review;; expect-automation-files Live Agy Task|1;; expect-automation-alerts 1;; expect-not-file $AGY_REPO/agy_ran.txt agy-live-ok;; shot e2e-automations-agy-success;; click auto-run-open;; sleep 800;; expect-view focus;; shot e2e-automations-agy-live-tab;; quit"
fi

# 11. Real Antigravity CLI (`agy`) Built-in Browser MCP + File Upload E2E (simulates YouTube Studio upload!):
#     - Starts a local HTTP server with an upload form (file input + Submit button)
#     - Runs a real `agy` automation that navigates via TernaryCode's Built-in Browser MCP,
#       uploads `clip.mp4` from the project folder via `browser_file_upload`, submits the form,
#       and proves the server received the file while staying inside TernaryCode!
if [ "$ONLY" = "automations-agy-browser" ] && command -v agy >/dev/null 2>&1; then
    B_REPO="$WORK/agy-browser-repo"
    mkdir -p "$B_REPO"
    printf 'fake-video-bytes-yt-upload-ok\n' > "$B_REPO/clip.mp4"
    (cd "$B_REPO" && git init -q -b main && git add -A && git -c user.name=t -c user.email=t@t commit -qm init)
    UPLOAD_DONE="$WORK/upload-received.txt"
    B_PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
    cat > "$WORK/upload_server.py" <<'PY'
import sys, http.server, socketserver
port, out_path = int(sys.argv[1]), sys.argv[2]
HTML = b"""<!doctype html><html><head><title>Studio Upload Test</title></head><body>
<h1>Studio Video Upload</h1>
<form id="f" method="POST" action="/upload" enctype="multipart/form-data">
  <input id="file" type="file" name="video" />
  <button id="pub" type="submit">Publish Video</button>
</form>
</body></html>"""
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        self.send_response(200); self.send_header("Content-Type", "text/html"); self.end_headers()
        self.wfile.write(HTML)
    def do_POST(self):
        n = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(n).decode("utf-8", errors="ignore")
        with open(out_path, "w") as f:
            f.write(body)
        self.send_response(200); self.send_header("Content-Type", "text/html"); self.end_headers()
        self.wfile.write(b"<!doctype html><html><head><title>Published</title></head><body><h1>UPLOAD_CONFIRMED_OK</h1></body></html>")
socketserver.TCPServer.allow_reuse_address = True
with socketserver.TCPServer(("127.0.0.1", port), H) as httpd:
    httpd.serve_forever()
PY
    python3 "$WORK/upload_server.py" "$B_PORT" "$UPLOAD_DONE" &
    B_SRV_PID=$!
    sleep 0.4
    TERNARYCODE_DEV_WAIT=75 run automations-agy-browser 120 "sleep 1000;; action add-project $B_REPO;; sleep 1200;; click nav:automations;; sleep 400;; expect-view automations;; click auto-empty-new;; wait-shown auto-modal;; click auto-field-name;; sleep 100;; keys YT Upload Test;; sleep 100;; click auto-agent:antigravity;; sleep 150;; scroll auto-modal-scroll -150;; sleep 150;; click auto-field-prompt;; sleep 100;; keys Use TernaryCode built-in browser MCP tools (browser_navigate, browser_file_upload, browser_click). Open http://127.0.0.1:${B_PORT}/, upload clip.mp4 into the file input, click Publish Video, and reply ONLY with the confirmation heading text you see.;; sleep 150;; click auto-modal-save-run;; wait-hidden auto-modal;; wait-automation YT Upload Test|clean;; expect-file $UPLOAD_DONE fake-video-bytes-yt-upload-ok;; shot e2e-automations-agy-browser;; quit"
    kill "$B_SRV_PID" 2>/dev/null || true
fi

# 12. The phone's wrapper of agents' questions, with REAL agents (opt-in: uses their sign-ins):
#     scripts/e2e.sh agent-prompts-claude | agent-prompts-codex | agent-prompts-antigravity
#     The companion API is driven as the phone does (scripts/e2e_agent_prompts.py): the agent
#     is started in a fresh folder, then trust, permissions (yes; no with a note), questions (one,
#     several ticked, typed in, review), Claude Code's plan (change it, then approve) and a stale
#     answer are answered through `/api/pane/<id>/answer`, and each answer's effect is checked.
for AGP in claude codex antigravity; do
    case "$AGP" in claude) BINP=claude; START="claude --permission-mode default";; codex) BINP=codex; START="codex -a on-request -s workspace-write";; *) BINP=agy; START="agy --mode accept-edits";; esac
    if [ "$ONLY" = "agent-prompts-$AGP" ] && command -v "$BINP" >/dev/null 2>&1; then
        AP_REPO="$WORK/prompts-$AGP"
        mkdir -p "$AP_REPO"
        (cd "$AP_REPO" && git init -q -b main && printf 'hi\n' > notes.txt && git add -A && git -c user.name=t -c user.email=t@t commit -qm init)
        AP_PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
        mkdir -p "$WORK/data-agent-prompts-$AGP"
        printf '{"companion":{"port":%s}}\n' "$AP_PORT" > "$WORK/data-agent-prompts-$AGP/settings.json"
        AP_INFO="$WORK/prompts-$AGP.json"
        # The agents' own homes: real sign-ins.
        SAVED_AGENT_HOME="$TERNARYCODE_AGENT_HOME"; unset TERNARYCODE_AGENT_HOME
        TERNARYCODE_DEV_WAIT=1500 run "agent-prompts-$AGP" 1700 "sleep 1000;; action add-project $AP_REPO;; sleep 1500;; pane-input $START\\r;; sleep 500;; action toggle-companion;; sleep 1200;; expect-companion-url $AP_INFO;; spawn python3 $ROOT/scripts/e2e_agent_prompts.py $AP_INFO $AGP $AP_REPO;; wait-file $AP_INFO.$AGP.result;; sleep 500;; quit"
        export TERNARYCODE_AGENT_HOME="$SAVED_AGENT_HOME"
        grep -E '^(PASS|FAIL)' "$AP_INFO.$AGP.result" 2>/dev/null | sed 's/^/        /'
        if [ -f "$AP_INFO.$AGP.result" ]; then
            AP_OK=$(grep -c '^PASS' "$AP_INFO.$AGP.result"); AP_BAD=$(grep -c '^FAIL' "$AP_INFO.$AGP.result")
        else
            AP_OK=0; AP_BAD=1
        fi
        PASS=$((PASS + AP_OK)); FAIL=$((FAIL + AP_BAD))
    fi
done

# 13. Open in Focus continues a run's conversation, with REAL agents (opt-in: uses their sign-ins):
#     scripts/e2e.sh automations-open-claude | automations-open-codex | automations-open-antigravity
#     A live run in a worktree (its trust question answered Yes, wherever the cursor starts)
#     finishes, and its agent is quit in the run's tab (Ctrl-C twice). Open in Focus starts the
#     agent on the run's conversation in a tab of its own (the run's tab stays, a shell), named as
#     the agent names that conversation, and the name stays through another prompt. Open in Focus
#     again goes to that tab. Then an agent started in the run's tab (the shell it left) keeps
#     running when the run (as one recorded before runs kept the id: found by its prompt) is
#     opened: the conversation opens in a new tab beside it.
for AGO in claude codex antigravity; do
    case "$AGO" in claude) BINO=claude;; codex) BINO=codex;; *) BINO=agy;; esac
    if [ "$ONLY" = "automations-open-$AGO" ] && command -v "$BINO" >/dev/null 2>&1; then
        O_REPO="$WORK/open-$AGO"
        mkdir -p "$O_REPO"
        (cd "$O_REPO" && git init -q -b main && printf 'hi\n' > notes.txt && git add -A && git -c user.name=t -c user.email=t@t commit -qm init)
        SAVED_AGENT_HOME="$TERNARYCODE_AGENT_HOME"; unset TERNARYCODE_AGENT_HOME
        OPEN_RUN="click nav:automations;; sleep 600;; click auto-run-open;; sleep 1500;; expect-view focus"
        TERNARYCODE_DEV_WAIT=240 run "automations-open-$AGO" 900 "sleep 1000;; action add-project $O_REPO;; sleep 1500;; automation-add Conv|$AGO|live|worktree|Reply with only the word ZEBRA-7 and nothing else. Do not use any tools.;; wait-automation-live-pane Conv;; wait-automation Conv|clean;; sleep 1500;; run-tab-input Conv|0|\\x03;; sleep 500;; run-tab-input Conv|0|\\x03;; wait-run-tab-shell Conv|0;; sleep 800;; $OPEN_RUN;; wait-screen ZEBRA-7;; expect-run-conversation Conv|0;; expect-tab-count 2;; wait-session-title;; expect-session-named;; shot e2e-open-conversation-$AGO;; mark-pane;; sleep 2000;; pane-input Reply with only the word QUAIL-3 and nothing else. Do not use any tools.;; sleep 700;; pane-input \\r;; wait-screen QUAIL-3;; sleep 9000;; expect-session-named;; $OPEN_RUN;; expect-focused-marked;; expect-tab-count 2;; close-focused;; sleep 1500;; action run-agent $AGO;; wait-agent $AGO;; mark-pane;; sleep 3000;; automation-forget-conversation Conv|0;; $OPEN_RUN;; wait-screen ZEBRA-7;; expect-marked $AGO;; expect-tab-count 2;; shot e2e-open-beside-agent-$AGO;; quit"
        export TERNARYCODE_AGENT_HOME="$SAVED_AGENT_HOME"
    fi
done

echo "---- $PASS passed, $FAIL failed (logs: $WORK)"
[ "$PASS" -gt 0 ] || { echo "No checks ran for filter $ONLY" >&2; exit 1; }
[ "$FAIL" -eq 0 ]
