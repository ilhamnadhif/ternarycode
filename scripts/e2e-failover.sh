# Sourced by e2e.sh. Run each supported direction with the normal launcher, PTY,
# foreground detection and account switcher, without touching real provider homes.
failover_case() {
    local src="$1" dst="$2" guard="${3:-}" name="failover-$1-$2${3:+-$3}"
    if [ -n "$ONLY" ] && [[ "$name" != *"$ONLY"* ]]; then return; fi
    local dir="$WORK/$name" data="$WORK/data-$name" src_bin="$src" dst_bin="$dst"
    local sid="11111111-1111-1111-1111-111111111111" prompt=UserPromptSubmit target=HANDOFF
    local slug history preset2 cross=true after draft=""
    if [ "$guard" = no-cross ]; then cross=false; fi
    mkdir -p "$data" "$dir/bin" "$dir/first" "$dir/second"
    if [ "$src" = antigravity ]; then src_bin=agy; prompt=PreInvocation; fi
    if [ "$dst" = antigravity ]; then dst_bin=agy; fi
    cat > "$dir/bin/$src_bin" <<'SH'
#!/bin/sh
here=$(dirname "$0")
if [ "$TC_AGENT_PROFILE" = first ]; then
    echo "STARTED-${0##*/}"
    while [ ! -f "$here/fire" ]; do sleep 0.1; done
    echo "Prior work: test fixture. API_KEY=private-fixture-value"
    case "${0##*/}" in
        claude) echo "You've hit your limit · resets in 30m" ;;
        codex) echo "■ Your workspace is out of credits. Ask your workspace owner to refill in order to continue." ;;
        agy) echo "Individual quota reached. Resets in 3h." ;;
        devin) echo "Error 429: Too many requests"; read -r line; exit 0 ;;
    esac
else
    # Discovery also runs this executable before launching the source CLI.
    # Only a launch bound to the fallback account is a transfer.
    [ "$TC_AGENT_PROFILE" = second ] || exit 11
    touch "$here/target-started"
    if [ -f "$here/rollback" ]; then exit 17; fi
    for arg in "$@"; do
        case "$arg" in
            *"handoff context saved at "*)
                doc=${arg#*handoff context saved at }
                doc=${doc%%)*}
                if [ ! -f "$here/draft" ]; then grep -q "Prior work: test fixture" "$doc" || exit 12; fi
                if grep -q unsent-783 "$doc"; then exit 18; fi
                grep -q "Interrupted task: fix checkout" "$doc" || exit 13
                if grep -q private-fixture-value "$doc"; then exit 14; fi
                echo "HANDOFF-${0##*/}"
                ;;
        esac
    done
    case "$*" in
        *"resume 11111111-1111-1111-1111-111111111111"*)
            root=${CLAUDE_CONFIG_DIR:-}
            if [ "${0##*/}" = codex ]; then root=${CODEX_HOME:-}; fi
            [ "$root" = "${here%/bin}/second" ] || exit 15
            grep -qr prior-turn "$root" || exit 16
            echo "RESUMED-${0##*/}"
            ;;
    esac
fi
sleep 90
SH
    chmod +x "$dir/bin/$src_bin"
    preset2=""
    if [ "$src" = "$dst" ]; then
        target=RESUMED
        slug=$(cd "$P1" && pwd -P | sed 's/[^A-Za-z0-9]/-/g')
        if [ "$src" = claude ]; then
            history="projects/$slug/$sid.jsonl"
        else
            history="sessions/2026/12/01/rollout-$sid.jsonl"
        fi
        mkdir -p "$dir/first/${history%/*}"
        printf '{"type":"session_meta","payload":{"id":"%s","cwd":"%s"}}\n{"type":"user","message":{"content":"prior-turn"}}\n' "$sid" "$P1" > "$dir/first/$history"
    else
        cp "$dir/bin/$src_bin" "$dir/bin/$dst_bin"
        preset2=',{"id":"'"$dst"'","name":"Target","agent":"'"$dst"'","command":"'"$dir/bin/$dst_bin"'"}'
    fi
    if [ "$guard" = draft ] || [ "$guard" = rollback ]; then
        draft="pane-input unsent-783;; wait-screen unsent-783;; "
        touch "$dir/bin/draft"
        if [ "$guard" = rollback ]; then touch "$dir/bin/rollback"; fi
    fi
    if [ "$guard" = conflict ]; then
        mkdir -p "$dir/second/${history%/*}"
        echo "divergent-history" > "$dir/second/$history"
    fi
    cat > "$data/settings.json" <<JSON
{"profiles":[
 {"id":"first","agent":"$src","config_dir":"$dir/first","api_key":"source-fixture","fallback_order":1},
 {"id":"second","agent":"$dst","config_dir":"$dir/second","api_key":"target-fixture","fallback_order":2}],
 "presets":[{"id":"$src","name":"Source","agent":"$src","command":"$dir/bin/$src_bin"}$preset2],
 "integrations":{"claude":"off","codex":"off","antigravity":"off","devin":"off"},
 "browser_agents":false,"failover":{"mode":"auto","cross_provider":$cross}}
JSON
    after="wait-screen $target-$dst_bin;; wait-agent $dst;; wait-shown usage-focus:second"
    if [ "$guard" = draft ]; then
        after+=";; sleep 1600;; expect-no-line unsent-783;; expect-shown usage-focus:second"
    elif [ "$guard" = rollback ]; then
        after="wait-file $dir/bin/target-started;; sleep 1800;; wait-agent $src;; wait-screen unsent-783;; expect-shown usage-focus:first"
    elif [ -n "$guard" ]; then
        after="wait-shown rate-limit-banner:2;; sleep 1500;; expect-shown usage-focus:first;; wait-agent $src"
    fi
    TERNARYCODE_AGENT_HOME="$dir" run "$name" 55 "sleep 1000;; action add-project $P1;; sleep 1000;; action run-agent $src;; wait-agent $src;; wait-screen STARTED-$src_bin;; hook-session $src $sid;; sleep 300;; hook . $src $prompt prompt fix checkout;; wait-status running;; ${draft}write-file $dir/bin/fire now;; $after;; quit"
    if [ "$guard" = no-cross ] || [ "$guard" = conflict ]; then
        if [ -d "$data/handoffs" ] || [ -f "$dir/bin/target-started" ]; then
            echo "FAIL  $name created a handoff or started the blocked target"
            FAIL=$((FAIL + 1))
        fi
        if [ "$guard" = conflict ] && ! grep -qx divergent-history "$dir/second/$history"; then
            echo "FAIL  $name changed the conflicting history"
            FAIL=$((FAIL + 1))
        fi
    elif [ ! -f "$dir/bin/target-started" ]; then
        echo "FAIL  $name never started the selected account"
        FAIL=$((FAIL + 1))
    elif [ "$src" = "$dst" ] && { [ -d "$data/handoffs" ] || ! cmp -s "$dir/first/$history" "$dir/second/$history"; }; then
        echo "FAIL  $name history was not copied intact or a handoff was created"
        FAIL=$((FAIL + 1))
    fi
}

for source_agent in claude codex antigravity devin; do
    for target_agent in claude codex antigravity devin; do
        # Antigravity and Devin have one active device login each.
        if [ "$source_agent" = "$target_agent" ] && [[ "$source_agent" = antigravity || "$source_agent" = devin ]]; then continue; fi
        failover_case "$source_agent" "$target_agent"
    done
done


# A blocked transfer must leave both the old CLI and any existing history intact.
failover_case codex codex conflict
failover_case codex claude no-cross


# A draft is discarded only after a successful launch. Never send it to another provider.
failover_case claude claude draft
failover_case codex codex draft
failover_case antigravity codex draft
failover_case codex claude draft
failover_case codex codex rollback
