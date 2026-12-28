#!/usr/bin/env bash
# End-to-end checks of the Browser panel on every system (debug build): macOS, Linux (an X11
# session) and, with its twin scripts/e2e-web.ps1, Windows. Each scenario runs TernaryCode with a
# private data folder and a `TERNARYCODE_DEV_SCRIPT`. The steps act through the app (its actions,
# its widgets, an agent's browser tools run by a preset, real clicks in pages), so the same
# scenarios check each system's web view: WebKit, WebView2, WebKitGTK.
#
#   scripts/e2e-web.sh            # all scenarios
#   scripts/e2e-web.sh agent      # only scenarios whose name contains "agent"
#
# Linux: run it in the X11 session (DISPLAY set); `xdotool` (if installed) types keys into a page
# for the scenario of the app's keys pressed in pages.
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
cargo build >/dev/null 2>&1 || { echo "build failed"; exit 1; }
if [ "$(uname)" = Linux ]; then
    cargo build -p tc-web >/dev/null 2>&1 || { echo "page helper build failed"; exit 1; }
fi
WORK=$(mktemp -d "${TMPDIR:-/tmp}/tc-e2e-web.XXXXXX")
BIN="$ROOT/target/debug/ternarycode"
HOOK="$ROOT/target/debug/ternarycode-hook"
ONLY="${1:-}"
PASS=0; FAIL=0

selected() {
    local names="$1"
    case "$1" in
        web-profiles) names+=" web-profiles-2";;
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

# A preset whose command runs an agent's tool calls in its pane: `m NAME` pipes NAME.json into
# the MCP server (as an agent starts it) and writes NAME.out, then says ok-NAME. Agents ask
# before other sites there (Settings) unless ASK=false: the scenarios of the question have it.
preset() { # data dir name, preset id, calls…
    local name="$1" id="$2"; shift 2
    local script="$WORK/$id.sh"
    { printf 'm() { "%s" mcp claude < "%s/$1.json" > "%s/$1.out"; echo "ok-$1"; }\n' "$HOOK" "$MCP" "$MCP"; for c in "$@"; do printf '%s\n' "$c"; done; } > "$script"
    mkdir -p "$WORK/data-$name"
    printf '{"browser_agent_js":true,"browser_agent_ask":%s,"presets":[{"id":"%s","name":"%s","command":"sh %s"}]}\n' "${ASK:-true}" "$id" "$id" "$script" > "$WORK/data-$name/settings.json"
}

P1="$WORK/alpha"; mkdir -p "$P1"; printf 'upload me\n' > "$P1/upload.txt"
SITE="$WORK/site"; mkdir -p "$SITE"; DL="$WORK/downloads"; mkdir -p "$DL"
MCP="$WORK/mcp"; mkdir -p "$MCP"
call() { printf '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"%s","arguments":%s}}\n' "$2" "$3" > "$MCP/$1.json"; }
WEBPORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
python3 -m http.server "$WEBPORT" --bind 127.0.0.1 --directory "$SITE" >/dev/null 2>&1 & WEB_PID=$!
trap 'kill $WEB_PID 2>/dev/null' EXIT
W="http://localhost:$WEBPORT"

# The pages.
printf '<!doctype html><title>TC Test Page</title><h1>Hello from the dev server</h1><a href="/second.html">Second page</a>\n' > "$SITE/index.html"
printf '<!doctype html><title>Second</title><h2>Second page</h2>\n' > "$SITE/second.html"
printf '<!doctype html><title>Agent Page</title><h1>Shop</h1><p id="count">Count: 0</p><script>let n = 0; function add() { n++; document.getElementById("count").textContent = "Count: " + n; console.log("clicked", n); }</script><button onclick="add()">Add one</button><input placeholder="Search"><a href="/second.html">Second page</a> <a href="https://example.com/">Elsewhere</a>\n' > "$SITE/agent.html"
printf 'hello download\n' > "$SITE/file.txt"
printf '<!doctype html><title>Dialogs</title><button id="rm" onclick="document.title = confirm(&quot;Remove Wool Beanie?&quot;) ? &quot;Removed&quot; : &quot;Kept&quot;">Remove</button><button id="hi" onclick="alert(&quot;Hello there&quot;); document.title = &quot;Alerted&quot;">Hello</button><button id="nm" onclick="document.title = &quot;Name: &quot; + prompt(&quot;Your name?&quot;, &quot;Dina&quot;)">Name</button><a id="dl" href="/file.txt" download>Get the file</a>\n' > "$SITE/dialogs.html"
printf '<!doctype html><title>Find Page</title><p>Linen shirt</p><p>Wool beanie</p><p>linen tote and LINEN scarf</p>\n' > "$SITE/find.html"
printf '<!doctype html><title>Pay Frame</title><body style="margin:0"><input id="card" style="position:absolute;left:10px;top:10px;width:200px;height:30px"><button style="position:absolute;left:10px;top:60px;width:100px;height:30px" onclick="parent.postMessage(&quot;paid:&quot; + document.getElementById(&quot;card&quot;).value, &quot;*&quot;)">Pay</button></body>\n' > "$SITE/frame.html"
printf '<!doctype html><title>Human Page</title><body style="margin:0;font:14px sans-serif"><form onsubmit="event.preventDefault(); document.title = &quot;Submitted: &quot; + this.q.value"><input name="q" aria-label="Search field" style="position:absolute;left:10px;top:10px;width:150px"><button style="position:absolute;left:170px;top:10px">Search</button></form><div role="button" style="position:absolute;left:10px;top:50px;width:100px;height:30px;background:#ddd" onmouseenter="document.title = &quot;Hovered&quot;">Hover me</div><div id="a" role="button" style="position:absolute;left:10px;top:90px;width:80px;height:30px;background:#cde">Drag A</div><div id="b" role="button" style="position:absolute;left:200px;top:90px;width:80px;height:30px;background:#edc">Target B</div><div role="button" draggable="true" style="position:absolute;left:10px;top:130px;width:80px;height:30px;background:#dec" ondragstart="event.dataTransfer.setData(&quot;text&quot;, &quot;c&quot;)">Card C</div><div role="button" style="position:absolute;left:200px;top:130px;width:80px;height:30px;background:#ced" ondragover="event.preventDefault()" ondrop="document.title = &quot;HTML5 drop &quot; + event.dataTransfer.getData(&quot;text&quot;)">Drop D</div><input type="file" aria-label="Receipt" style="position:absolute;left:10px;top:170px" onchange="document.title = &quot;File: &quot; + this.files[0].name"><iframe title="Pay" src="http://127.0.0.1:%s/frame.html" style="position:absolute;left:20px;top:220px;width:320px;height:120px;border:0"></iframe><script>let down = false; document.getElementById("a").addEventListener("pointerdown", () => down = true); document.addEventListener("pointerup", (e) => { const t = document.elementFromPoint(e.clientX, e.clientY); if (down && t && t.id === "b") document.title = "Dropped on B"; down = false; }); addEventListener("message", (e) => { if (String(e.data).startsWith("paid:")) document.title = "Paid: " + String(e.data).slice(5); });</script></body>\n' "$WEBPORT" > "$SITE/human.html"
printf '<!doctype html><title>Popup Opener</title><button id="signin" style="font:30px sans-serif;margin:40px;padding:20px">Sign in</button><script>document.getElementById("signin").onclick = function () { window.open("/signin.html", "signin", "width=480,height=560"); }; window.addEventListener("message", function (e) { if (e.origin === location.origin) document.title = "Signed in: " + e.data; });</script>\n' > "$SITE/popup.html"
printf '<!doctype html><title>Sign In Page</title><h1>Sign in</h1><script>setTimeout(function () { window.opener.postMessage("tc-ok", "*"); window.close(); }, 1500);</script>\n' > "$SITE/signin.html"
printf '<!doctype html><title>New Window Page</title><a id="nw" href="/second.html" target="_blank" style="display:block;font:40px sans-serif;padding:30px 20px;height:200px">New window</a>\n' > "$SITE/newwin.html"
printf '<!doctype html><title>Keys Page</title><input id="k" autofocus style="font:30px sans-serif" oninput="document.title = &quot;Keys: &quot; + this.value">\n' > "$SITE/keys.html"

# A page in the panel: placed where its pane is, hidden under the palette (its picture shows),
# back after; another address typed into its address field; a second page in a new tab; the
# first one again by its tab.
run web-basic 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web $W/;; wait-browser TC Test Page;; wait-pages 3*;; wait-panel shown;; sleep 800;; expect-web-placed;; web-shot web-basic-page;; shot web-basic;; action palette;; sleep 600;; expect-web-hidden;; key esc;; sleep 600;; expect-web-placed;; action browser-address;; sleep 300;; keys $W/second.html\\r;; wait-browser Second;; action new-browser-tab;; wait-pages 3,4*;; action browser-address;; sleep 300;; keys $W/\\r;; wait-browser TC Test Page;; click page-tab:3;; wait-pages 3*,4;; wait-browser Second;; sleep 500;; expect-web-placed;; quit"

# An agent's browser tools: open, read, click, type, the console, its own script, a picture,
# a link, back, scroll; a link to another site asks the user first (Block).
call nav browser_navigate "{\"url\":\"localhost:$WEBPORT/agent.html\"}"
call add browser_click '{"ref":"e1","element":"Add one button"}'
call typ browser_type '{"ref":"e2","element":"Search field","text":"linen"}'
call con browser_console_messages '{}'
call js browser_evaluate '{"function":"() => document.title + \" / \" + n"}'
call pic browser_take_screenshot '{}'
call sec browser_click '{"ref":"e3","element":"Second page link"}'
call bak browser_navigate_back '{}'
call scr browser_scroll '{"direction":"down"}'
call away browser_click '{"ref":"e4","element":"Elsewhere link"}'
preset web-agent agent 'm nav; m add; m typ; m con; m js; m pic; m sec; m bak; m scr; m away'
run web-agent 120 "sleep 1000;; action add-project $P1;; sleep 1500;; action run agent;; wait-screen ok-nav;; wait-pages 3*;; expect-file $MCP/nav.out Page: Agent Page;; expect-file $MCP/nav.out [ref=e1];; wait-screen ok-add;; expect-file $MCP/add.out Count: 1;; wait-screen ok-typ;; expect-file $MCP/typ.out linen;; wait-screen ok-con;; expect-file $MCP/con.out [log] clicked 1;; wait-screen ok-js;; expect-file $MCP/js.out Agent Page / 1;; wait-screen ok-pic;; expect-file $MCP/pic.out image/png;; wait-screen ok-sec;; expect-file $MCP/sec.out Page: Second;; wait-screen ok-bak;; expect-file $MCP/bak.out Page: Agent Page;; wait-screen ok-scr;; expect-file $MCP/scr.out Scrolled down.;; wait-shown browser-ask:3;; shot web-agent-ask;; click browser-block:3;; wait-screen ok-away;; expect-file $MCP/away.out Blocked by the user: example.com;; quit"

# An agent as a person: keys typed and submitted, hover, a pointer drag and the page's own drag
# and drop, a file chosen for a file field (one outside the project refused), clicks and keys
# at points of a frame of another site.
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
preset web-agent-human hum 'm hnav; m hq; m htype; m hhover; m hdrag; m hdnd; m hup; m hbad; m hshot; m hxy1; m htype2; m hxy2'
run web-agent-human 120 "sleep 1000;; action add-project $P1;; sleep 1500;; action run hum;; wait-screen ok-htype;; wait-screen ok-hdrag;; wait-screen ok-hbad;; wait-screen ok-hxy1;; wait-screen ok-hxy2;; expect-file $MCP/hnav.out [ref=e8];; expect-file $MCP/htype.out Page: Submitted: hello;; expect-file $MCP/hhover.out Page: Hovered;; expect-file $MCP/hdrag.out Page: Dropped on B;; expect-file $MCP/hdnd.out Page: HTML5 drop c;; expect-file $MCP/hup.out Page: File: upload.txt;; expect-file $MCP/hbad.out outside the project;; expect-file $MCP/hshot.out CSS pixels;; expect-file $MCP/hxy2.out Page: Paid: 4242;; web-shot web-agent-human;; quit"

# A page's dialogs show as a bar above it and the page goes on with the answer; a download
# lands in the downloads folder and is listed.
run web-dialogs 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web $W/dialogs.html;; wait-browser Dialogs;; wait-pages 3*;; sleep 800;; web-click document.getElementById('rm');; wait-dialog Remove Wool Beanie;; expect-shown browser-dialog:3;; shot web-dialog;; click browser-dialog-cancel:3;; wait-browser Kept;; expect-hidden browser-dialog:3;; web-click document.getElementById('rm');; wait-dialog Remove Wool Beanie;; click browser-dialog-ok:3;; wait-browser Removed;; web-click document.getElementById('hi');; wait-dialog Hello there;; click browser-dialog-ok:3;; wait-browser Alerted;; web-click document.getElementById('nm');; wait-dialog Your name;; click browser-dialog-ok:3;; wait-browser Name: Dina;; web-click document.getElementById('dl');; wait-download file.txt;; expect-file $DL/file.txt hello download;; expect-shown browser-downloads:3;; quit"

# An agent told of a dialog its click opened answers it; it hears where a download went.
call dnav browser_navigate "{\"url\":\"localhost:$WEBPORT/dialogs.html\"}"
call drm browser_click '{"ref":"e1","element":"Remove button"}'
call dno browser_handle_dialog '{"accept":false}'
call dnm browser_click '{"ref":"e3","element":"Name button"}'
call dyes browser_handle_dialog '{"accept":true,"promptText":"Ada"}'
call ddl browser_click '{"ref":"e4","element":"Get the file link"}'
preset web-agent-dialogs dlg 'm dnav; m drm; m dno; m dnm; m dyes; m ddl'
rm -f "$DL/file.txt"
run web-agent-dialogs 90 "sleep 1000;; action add-project $P1;; sleep 1500;; action run dlg;; wait-screen ok-ddl;; expect-file $MCP/drm.out A dialog is open in the page (confirm;; expect-file $MCP/dno.out Dismissed the dialog;; expect-file $MCP/dno.out Page: Kept;; expect-file $MCP/dnm.out A dialog is open in the page (prompt;; expect-file $MCP/dyes.out Page: Name: Ada;; expect-file $MCP/ddl.out Downloaded file.txt to $DL/file.txt;; quit"

# Find in page (counted, round), zoom (the toolbar's chip shows it; a click resets it), the
# Web Inspector.
run web-tools 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web $W/find.html;; wait-browser Find Page;; wait-pages 3*;; sleep 800;; page-find linen;; wait-page-find 1/3;; expect-shown browser-find:3;; page-find-next;; wait-page-find 2/3;; page-find-next;; wait-page-find 3/3;; page-find-next;; wait-page-find 1/3;; page-find-prev;; wait-page-find 3/3;; shot web-find;; page-find zzz;; wait-page-find 0/0;; page-zoom 1;; sleep 400;; expect-page-zoom 1.1;; expect-shown browser-zoom:3;; click browser-zoom:3;; sleep 400;; expect-page-zoom 1;; page-inspect;; wait-inspector;; quit"

# A sign-in pop-up (window.open with a size, after a click in the page): it opens tied to the
# page, reports back through window.opener and closes itself; the page goes on signed in, with
# no new page in the panel. A link to a new window opens a new page in the panel.
run web-popup 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web $W/popup.html;; wait-browser Popup Opener;; wait-pages 3*;; sleep 1000;; web-click document.getElementById('signin');; wait-browser Signed in: tc-ok;; wait-pages 3*;; action open-web $W/newwin.html;; wait-browser New Window Page;; sleep 800;; web-click document.getElementById('nw');; wait-pages 3,4*;; wait-browser Second;; quit"

# An agent's click that opens a sign-in pop-up: the agent hears of it and its next steps act in
# it; its click there signs the page in and the pop-up closes; browser_navigate closes an open
# pop-up. A pop-up to a site the agent may not open is asked about first (Block: not opened).
printf '<!doctype html><title>Agent Popup Opener</title><button onclick="window.open(&quot;/agentsignin.html&quot;, &quot;s&quot;, &quot;width=480,height=560&quot;)">Sign in</button><button onclick="window.open(&quot;http://tc-popup.invalid/x&quot;, &quot;w&quot;, &quot;width=400,height=400&quot;)">Sign in elsewhere</button><script>window.addEventListener("message", function (e) { if (e.origin === location.origin) document.title = "Signed in: " + e.data; });</script>\n' > "$SITE/agentpop.html"
printf '<!doctype html><title>Agent Sign In</title><button onclick="window.opener.postMessage(&quot;agent-ok&quot;, &quot;*&quot;); window.close();">Continue</button>\n' > "$SITE/agentsignin.html"
call pnav browser_navigate "{\"url\":\"localhost:$WEBPORT/agentpop.html\"}"
call pclick browser_click '{"ref":"e1","element":"Sign in button"}'
call pcont browser_click '{"ref":"e1","element":"Continue button"}'
call pclick2 browser_click '{"ref":"e1","element":"Sign in button"}'
call pnav2 browser_navigate "{\"url\":\"localhost:$WEBPORT/agentpop.html\"}"
call pelse browser_click '{"ref":"e2","element":"Sign in elsewhere button"}'
preset web-agent-popup pop 'm pnav; m pclick; sleep 3; m pcont; m pclick2; sleep 2; m pnav2; m pelse'
run web-agent-popup 90 "sleep 1000;; action add-project $P1;; sleep 1500;; action run pop;; wait-screen ok-pnav;; expect-file $MCP/pnav.out Page: Agent Popup Opener;; wait-screen ok-pclick;; expect-file $MCP/pclick.out A pop-up window opened;; expect-file $MCP/pclick.out Page: Agent Sign In (a pop-up window);; wait-screen ok-pcont;; expect-file $MCP/pcont.out The pop-up window closed;; expect-file $MCP/pcont.out Page: Signed in: agent-ok;; wait-screen ok-pclick2;; wait-screen ok-pnav2;; expect-file $MCP/pnav2.out The pop-up window closed;; expect-file $MCP/pnav2.out Page: Agent Popup Opener;; wait-shown browser-ask:3;; click browser-block:3;; wait-screen ok-pelse;; expect-file $MCP/pelse.out Blocked by the user: tc-popup.invalid;; quit"

# An agent's first browser call after a prompt shows the Browser panel. The user hides it; the
# agent's next call (no prompt since) leaves it hidden; after the user types into the agent's
# terminal (a prompt), its next call shows it again.
call snav browser_navigate "{\"url\":\"localhost:$WEBPORT/agent.html\"}"
call ssnap browser_snapshot '{}'
call ssnap2 browser_snapshot '{}'
call ssnapb browser_snapshot '{}'
ASK=false preset web-agent-show show 'm snav' "while [ ! -f \"$MCP/go\" ]; do sleep 0.2; done" 'm ssnap' "while [ ! -f \"$MCP/go2\" ]; do sleep 0.2; done" 'm ssnapb' 'read a' 'm ssnap2'
run web-agent-show 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action run show;; wait-screen ok-snav;; wait-panel shown;; action show-browser;; wait-panel hidden;; write-file $MCP/go go;; wait-screen ok-ssnap;; sleep 500;; wait-panel hidden;; expect-file $MCP/ssnap.out Page: Agent Page;; keys typed;; sleep 300;; write-file $MCP/go2 go;; wait-screen ok-ssnapb;; sleep 500;; wait-panel hidden;; keys again\\r;; wait-screen ok-ssnap2;; wait-panel shown;; quit"

# The update dialog (a release from a test feed; Later at launch, then Update in the status
# bar) covers the page: its web view hides under it and comes back after Later.
printf '{"tag_name":"v99.0.0","html_url":"https://example.invalid/releases/v99.0.0","published_at":"2026-11-18T00:00:00Z","body":"Test release","assets":[]}\n' > "$WORK/feed.json"
mkdir -p "$WORK/data-web-update"; printf '{"check_updates":true}\n' > "$WORK/data-web-update/settings.json"
export TERNARYCODE_UPDATE_FEED="file://$WORK/feed.json"
run web-update 60 "sleep 1000;; action add-project $P1;; wait-shown update-close;; sleep 500;; key esc;; wait-hidden update-close;; action open-web $W/;; wait-browser TC Test Page;; wait-pages 3*;; sleep 800;; expect-web-placed;; click update-button;; wait-shown update-close;; sleep 800;; expect-web-hidden;; shot web-update;; click update-close;; wait-hidden update-close;; sleep 800;; expect-web-placed;; quit"
unset TERNARYCODE_UPDATE_FEED

# Asked to close the browser, an agent closes its page: the user's page stays, in front; with
# panel the panel hides too (the user's page kept); with no page of its own it says so.
call cnav browser_navigate "{\"url\":\"localhost:$WEBPORT/agent.html\"}"
call ccls browser_close '{}'
call cnav2 browser_navigate "{\"url\":\"localhost:$WEBPORT/second.html\"}"
call cpanel browser_close '{"panel":true}'
call cnone browser_close '{}'
ASK=false preset web-agent-close cls 'm cnav; sleep 3; m ccls; sleep 3; m cnav2; sleep 3; m cpanel; sleep 3; m cnone'
# The user's page is on another site (127.0.0.1, not localhost): the agent opens its own.
run web-agent-close 90 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web http://127.0.0.1:$WEBPORT/;; wait-browser TC Test Page;; wait-pages 3*;; action run cls;; wait-screen ok-cnav;; expect-file $MCP/cnav.out Page: Agent Page;; wait-screen ok-ccls;; wait-pages 3*;; wait-panel shown;; expect-file $MCP/ccls.out Closed your page;; expect-file $MCP/ccls.out it shows “TC Test Page” now;; wait-screen ok-cnav2;; expect-file $MCP/cnav2.out Page: Second;; wait-screen ok-cpanel;; wait-panel hidden;; wait-pages 3*;; expect-file $MCP/cpanel.out The Browser panel is hidden.;; wait-screen ok-cnone;; expect-file $MCP/cnone.out You had no page open;; quit"

# Pages that sleep out of view and the ones that don't: a page playing sound and a page with a
# form being filled in stay awake while a quiet one sleeps; the tab's speaker mutes a page and
# lets it play again; a page closed opens again (Reopen Closed Page). Sleep after 4 s here.
python3 -c "import wave; w = wave.open('$SITE/tone.wav', 'wb'); w.setnchannels(1); w.setsampwidth(2); w.setframerate(8000); w.writeframes(b'\0\0' * 8000); w.close()"
printf '<!doctype html><title>Sound Page</title><audio id="s" loop src="/tone.wav"></audio><button id="play" onclick="document.getElementById(&quot;s&quot;).play()" style="font:30px sans-serif;margin:40px">Play</button>\n' > "$SITE/sound.html"
printf '<!doctype html><title>Form Page</title><form><textarea id="msg" name="msg"></textarea></form>\n' > "$SITE/form.html"
export TERNARYCODE_SLEEP_SECS=4
run web-page-life 90 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web $W/sound.html;; wait-browser Sound Page;; wait-pages 3*;; sleep 800;; web-log document.getElementById('s').play().then(() => 'playing');; wait-page 3 audible;; action new-browser-tab;; wait-pages 3,4*;; action browser-address;; sleep 300;; keys $W/form.html\\r;; wait-browser Form Page;; sleep 500;; web-log (() => { const m = document.getElementById('msg'); m.value = 'half a message'; m.dispatchEvent(new Event('input', { bubbles: true })); return 'typed'; })();; wait-page 4 editing;; action new-browser-tab;; wait-pages 3,4,5*;; action browser-address;; sleep 300;; keys $W/second.html\\r;; wait-browser Second;; click panel-close;; wait-panel hidden;; wait-page 5 asleep;; sleep 2000;; wait-page 3 awake;; wait-page 4 awake;; action show-browser;; wait-panel shown;; click page-tab:3;; wait-pages 3*,4,5;; wait-shown page-mute:3;; click page-mute:3;; wait-page 3 muted;; shot web-page-muted;; click page-mute:3;; wait-page 3 unmuted;; wait-page 3 audible;; click page-tab:5;; wait-browser Second;; click page-close:5;; wait-page 5 gone;; action reopen-page;; wait-browser Second;; wait-page front user;; quit"
unset TERNARYCODE_SLEEP_SECS

# Repeated ⌘W / Ctrl+W while Browser has focus closes Browser tabs one by one without jumping
# prematurely to the Agent/terminal pane, and a rapid extra close right after the last Browser tab
# never kills the terminal pane.
run web-close-repeated 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web $W/;; wait-browser TC Test Page;; wait-pages 3*;; action new-browser-tab;; wait-pages 3,4*;; action browser-address;; sleep 300;; keys $W/second.html\\r;; wait-browser Second;; action new-browser-tab;; wait-pages 3,4,5*;; action browser-address;; sleep 300;; keys $W/form.html\\r;; wait-browser Form Page;; sleep 500;; click page-tab:5;; wait-page-focus;; action close-pane;; wait-pages 3,4*;; wait-page-focus;; action close-pane;; wait-pages 3*;; wait-page-focus;; action close-pane;; wait-pages -;; action close-pane;; sleep 200;; wait-tabs 0:2;; sleep 500;; action split-right;; wait-tabs 0:2,6;; sleep 500;; action close-pane;; wait-tabs 0:2;; quit"

# An agent works in a page of the user's already on the site it opens, when that page is idle
# (no new page); browser_tabs lists the pages, opens one of its own, picks one, closes one; it
# hears of another page playing sound when its page plays too. Its terminal closed: its page
# out of view closes, its page in view stays as the user's.
call bnav browser_navigate "{\"url\":\"localhost:$WEBPORT/second.html\"}"
call blist browser_tabs '{"action":"list"}'
call bnew browser_tabs "{\"action\":\"new\",\"url\":\"localhost:$WEBPORT/sound.html\"}"
call bplay browser_click '{"ref":"e1","element":"Play button"}'
call bsel browser_tabs '{"action":"select","index":1}'
call bnav2 browser_navigate "{\"url\":\"localhost:$WEBPORT/sound.html\"}"
call bplay2 browser_click '{"ref":"e1","element":"Play button"}'
call bcls browser_tabs '{"action":"close","index":2}'
call bnew2 browser_tabs "{\"action\":\"new\",\"url\":\"localhost:$WEBPORT/agent.html\"}"
call bnew3 browser_tabs "{\"action\":\"new\",\"url\":\"localhost:$WEBPORT/form.html\"}"
ASK=false preset web-agent-tabs tabs 'm bnav; m blist; m bnew; m bplay; m bsel; m bnav2; m bplay2; m bcls; m bnew2; m bnew3'
run web-agent-tabs 120 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web $W/;; wait-browser TC Test Page;; wait-pages 3*;; action run tabs;; wait-screen ok-bnav;; expect-file $MCP/bnav.out The user had localhost:$WEBPORT open already (tab 1;; expect-file $MCP/bnav.out Page: Second;; wait-pages 3*;; wait-page 3 user;; wait-screen ok-blist;; expect-file $MCP/blist.out 1. “Second”;; expect-file $MCP/blist.out the user's · your tools act here;; wait-screen ok-bnew;; expect-file $MCP/bnew.out Page: Sound Page;; wait-screen ok-bplay;; wait-screen ok-bsel;; expect-file $MCP/bsel.out Page: Second;; wait-screen ok-bplay2;; expect-file $MCP/bplay2.out Also playing sound: tab 2, “Sound Page” (your page);; wait-screen ok-bcls;; expect-file $MCP/bcls.out Closed your page;; wait-screen ok-bnew3;; expect-file $MCP/bnew3.out Page: Form Page;; wait-page-count 3;; shot web-agent-tabs;; action close-pane;; wait-page-count 2;; wait-page front user;; wait-browser Form Page;; expect-screen-count ok-bnew3 0;; quit"

# An agent opens another site at once (no question, as by default); its page asleep a while
# after its agent ended closes (3 s here); its page in view stays.
call enav browser_navigate "{\"url\":\"localhost:$WEBPORT/second.html\"}"
call eext browser_navigate '{"url":"http://tc-popup.invalid/x"}'
call enew browser_tabs "{\"action\":\"new\",\"url\":\"localhost:$WEBPORT/agent.html\"}"
ASK=false preset web-agent-ended ended 'm enav; m eext; m enew'
export TERNARYCODE_SLEEP_SECS=4 TERNARYCODE_AGENT_PAGE_SECS=3
run web-agent-ended 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action run ended;; wait-screen ok-eext;; expect-file $MCP/eext.out tc-popup.invalid;; expect-hidden browser-ask:*;; wait-screen ok-enew;; wait-browser Agent Page;; wait-page-count 2;; sleep 5000;; wait-page-count 1;; wait-page front agent;; wait-page front awake;; quit"
unset TERNARYCODE_SLEEP_SECS TERNARYCODE_AGENT_PAGE_SECS

# The app's keys pressed while a page has the keyboard (Windows, Linux: the page's window gets
# them): Ctrl+F opens the page's find bar, Ctrl+L its address field; other keys stay the page's.
if [ "$(uname)" = Linux ] && command -v xdotool >/dev/null; then
    # A real click on the page (the window's page area), then real keys.
    printf 'W=$(xdotool search --onlyvisible --name "^TernaryCode$" | head -1); eval $(xdotool getwindowgeometry --shell "$W"); xdotool mousemove $((X + WIDTH * 3 / 4)) $((Y + 130)) click 1; sleep 1; xdotool type --delay 80 abc; sleep 1; xdotool key ctrl+f\n' > "$WORK/xkeys.sh"
    run web-keys 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web $W/keys.html;; wait-browser Keys Page;; wait-pages 3*;; sleep 1500;; spawn sh $WORK/xkeys.sh;; wait-page-focus;; wait-browser Keys: abc;; wait-shown browser-find:3;; quit"
    # The user's keyboard moved to a terminal by a key (not a click): the page they clicked in lets
    # go of it, and the user's real keys go to the terminal, not into the page (it once kept the
    # keyboard, and the next prompt went into the browser).
    printf 'W=$(xdotool search --onlyvisible --name "^TernaryCode$" | head -1); eval $(xdotool getwindowgeometry --shell "$W"); xdotool mousemove $((X + WIDTH * 3 / 4)) $((Y + 130)) click 1\n' > "$WORK/xclick.sh"
    printf 'xdotool type --delay 60 "echo kept-\\$((40+2))"; xdotool key Return\n' > "$WORK/xtype.sh"
    run web-focus 60 "sleep 1000;; action add-project $P1;; sleep 1500;; action open-web $W/keys.html;; wait-browser Keys Page;; wait-pages 3*;; sleep 1500;; spawn sh $WORK/xclick.sh;; wait-page-focus;; sleep 600;; expect-page-keyboard yes;; focus-pane 0;; sleep 800;; expect-page-focus no;; expect-page-keyboard no;; spawn sh $WORK/xtype.sh;; wait-screen kept-42;; wait-web document.getElementById('k').value => \"\";; quit"
fi

# Browser profiles: logins of their own. who.html shows the cookie and the storage it finds
# ("?set=X" keeps X, then goes back to the plain address). alpha keeps "a" in Default, then gets
# a profile of its own (Client Acme), empty, where it keeps "b"; switching back and forth (an
# action, and the chip's menu) shows each one's; a sign-in pop-up and an agent's page see the
# page's (its own, or the user's it borrows: the page in front after). After a restart alpha is
# still in Client Acme; Clear empties only it; Delete sends
# alpha back to Default and the profile's folder goes (Linux).
printf '<!doctype html><title>Who</title><body><script>var q = new URLSearchParams(location.search).get("set"); if (q) { document.cookie = "who=" + q + "; path=/; max-age=3600"; localStorage.setItem("who", q); location.replace("/who.html"); } else { var m = document.cookie.match(/(?:^|; )who=([^;]*)/); document.title = "Who: " + (m ? m[1] : "none") + " / " + (localStorage.getItem("who") || "none"); }</script></body>\n' > "$SITE/who.html"
printf '<!doctype html><title>Popup Who</title><button id="go" style="font:30px sans-serif;margin:40px;padding:20px">Sign in</button><script>document.getElementById("go").onclick = function () { window.open("/whopopup.html", "who", "width=420,height=420"); }; window.addEventListener("message", function (e) { if (e.origin === location.origin) document.title = "Popup saw: " + e.data; });</script>\n' > "$SITE/whopop.html"
printf '<!doctype html><title>Who Popup</title><script>var m = document.cookie.match(/(?:^|; )who=([^;]*)/); setTimeout(function () { window.opener.postMessage(m ? m[1] : "none", "*"); window.close(); }, 600);</script>\n' > "$SITE/whopopup.html"
call wnav browser_navigate "{\"url\":\"localhost:$WEBPORT/who.html\"}"
ASK=false preset web-profiles prof 'm wnav'
run web-profiles 150 "sleep 1000;; action add-project $P1;; sleep 1500;; sleep 1000;; action open-web $W/who.html?set=a;; wait-pages 3*;; wait-browser Who: a / a;; wait-store default;; wait-shown browser-profile:3;; action web-profile-new Client Acme;; wait-store Client Acme;; wait-browser Who: none / none;; sleep 500;; expect-shown browser-profile:3;; save-web-profile-id Client Acme $WORK/acme-id.txt;; action browser-address;; sleep 300;; keys $W/who.html?set=b\\r;; wait-browser Who: b / b;; action web-profile-use default;; wait-store default;; wait-browser Who: a / a;; click browser-profile:3;; sleep 600;; shot web-profile-menu;; click-web-profile Client Acme;; wait-store Client Acme;; wait-browser Who: b / b;; action browser-address;; sleep 300;; keys $W/whopop.html\\r;; wait-browser Popup Who;; sleep 800;; web-click document.getElementById('go');; wait-browser Popup saw: b;; action run prof;; wait-screen ok-wnav;; expect-file $MCP/wnav.out Who: b / b;; quit"
# The whole data folder: on Linux the profiles' logins are in it (WebKit's stores on macOS).
if selected web-profiles-2; then rm -rf "$WORK/data-web-profiles-2"; cp -R "$WORK/data-web-profiles" "$WORK/data-web-profiles-2" || exit 1; fi
GONE=""; [ "$(uname)" = Linux ] && GONE="expect-web-store-dir $WORK/acme-id.txt yes;; "
GONE_AFTER=""; [ "$(uname)" = Linux ] && GONE_AFTER="expect-web-store-dir $WORK/acme-id.txt no;; "
# The agent can leave its own page in front on restart. Check the visible toolbar, not the original page ID.
run web-profiles-2 120 "sleep 2000;; wait-store Client Acme;; wait-browser Who: b / b;; ${GONE}action web-profile-clear Client Acme;; sleep 2000;; action browser-reload;; wait-browser Who: none / none;; action web-profile-use default;; wait-store default;; wait-browser Who: a / a;; action web-profile-delete Client Acme;; wait-store default;; expect-web-profiles 0 1;; wait-shown browser-profile:*;; wait-doomed 0;; ${GONE_AFTER}quit"

# Match the Windows launch checks. Native agents must stay connected and
# OpenCode must stay alive in the shell. No prompts are sent to the installed CLIs.
for pair in claude:claude codex:codex opencode:opencode antigravity:agy; do
    id=${pair%%:*}; program=${pair#*:}
    if command -v "$program" >/dev/null; then
        if [ "$id" = opencode ]; then
            check="keys opencode\r;; wait-agent $id;; sleep 6000;; wait-agent $id;; expect-screen-count command not found 0"
        else
            check="action run-agent $id;; wait-chat-ready;; expect-native-chat $id;; sleep 6000;; expect-native-chat $id"
        fi
        run "run-agent-$id" 60 "sleep 1000;; action add-project $P1;; sleep 1500;; $check;; shot agent-$id;; quit"
    else
        echo "skip  run-agent-$id ($program is not installed)"
    fi
done

echo "== $PASS checks passed, $FAIL failed (logs in $WORK)"
[ "$PASS" -gt 0 ] || { echo "No checks ran for filter $ONLY" >&2; exit 1; }
[ "$FAIL" -eq 0 ]
