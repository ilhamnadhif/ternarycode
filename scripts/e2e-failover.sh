# Sourced by e2e.sh. Exercise native app-server, stream-json and ACP launches
# against isolated homes and the test keyring. No real provider credentials.
failover_case() {
    local src="$1" dst="$2" guard="${3:-}" name="failover-$1-$2${3:+-$3}"
    if [ -n "$ONLY" ] && [[ "$name" != *"$ONLY"* ]]; then return; fi
    local dir="$WORK/$name" data="$WORK/data-$name" src_bin="$src" dst_bin="$dst"
    local sid="11111111-2222-3333-4444-555555555555" agy="" history="" preset2="" cross=true after draft=""
    if [ "$guard" = no-cross ]; then cross=false; fi
    mkdir -p "$data" "$dir/bin" "$dir/first" "$dir/second" "$WORK/keyring"
    if [ "$src" = antigravity ]; then src_bin=agy; agy=first; fi
    if [ "$dst" = antigravity ]; then dst_bin=agy; agy=second; fi
    if [ -n "$agy" ]; then
        printf '{"fixture":"%s"}\n' "$agy" > "$WORK/keyring/gemini__antigravity.bin"
    fi
    cp "$ROOT/scripts/e2e-native-chat.py" "$dir/bin/$src_bin"
    chmod +x "$dir/bin/$src_bin"
    if [ "$src" = "$dst" ]; then
        if [ "$src" = claude ]; then
            sid=test-claude
            history="projects/$(cd "$P1" && pwd -P | sed 's/[^A-Za-z0-9]/-/g')/$sid.jsonl"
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
        draft="click chat-composer;; keys unsent-783;; expect-chat-composer unsent-783;; "
    fi
    if [ "$guard" = conflict ]; then
        mkdir -p "$dir/second/${history%/*}"
        echo "divergent-history" > "$dir/second/$history"
    fi
    cat > "$data/settings.json" <<JSON
{"profiles":[
 {"id":"first","agent":"$src","config_dir":"$dir/first","api_key":"source-fixture","fallback_order":1},
 {"id":"second","agent":"$dst","config_dir":"$dir/second","api_key":"target-fixture","fallback_order":2}],
 "agy_active_account":"$agy","presets":[{"id":"$src","name":"Source","agent":"$src","command":"$dir/bin/$src_bin"}$preset2],
 "integrations":{"claude":"off","codex":"off","antigravity":"off"},
 "browser_agents":false,"failover":{"mode":"auto","cross_provider":$cross}}
JSON
    after="wait-chat-failover first second;; wait-chat-ready;; wait-chat-reply Transfer verified;; expect-native-chat $dst;; wait-shown usage-focus:second"
    if [ "$guard" = draft ]; then
        after+=";; expect-chat-composer unsent-783"
    elif [ "$guard" = rollback ]; then
        after="wait-file $dir/bin/target-started;; sleep 1300;; wait-chat-ready;; expect-native-chat $src $sid;; expect-chat-profile first;; expect-chat-contains without resending;; expect-chat-composer unsent-783;; expect-shown usage-focus:first"
    elif [ -n "$guard" ]; then
        after="wait-chat-state idle;; sleep 1200;; expect-chat-profile first;; expect-shown usage-focus:first"
    fi
    local start="sleep 1000;; action add-project $P1;; sleep 1200;; action run-agent $src;; wait-chat-ready;; expect-native-chat $src;; expect-chat-profile first;; sleep 1200"
    TERNARYCODE_AGENT_HOME="$dir" TERNARYCODE_DEV_CHAT_BIN="$dir/bin" TC_TEST_FAILOVER="$name" run "$name" 55 "$start;; chat-send fix checkout;; wait-chat-state running;; ${draft}write-file $dir/bin/fire now;; wait-file $dir/bin/limited;; $after;; quit"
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
    elif [ "$src" != "$dst" ]; then
        local doc="$data/handoffs/pane-3.md"
        if ! grep -q 'Prior work' "$doc" || ! grep -q 'fix checkout' "$doc" || grep -Eq 'private-fixture-value|unsent-783' "$doc"; then
            echo "FAIL  $name missing or unsafe handoff"
            FAIL=$((FAIL + 1))
        fi
    fi
}

for source_agent in claude codex antigravity; do
    for target_agent in claude codex antigravity; do
        # Antigravity has one active device login.
        if [ "$source_agent" = antigravity ] && [ "$target_agent" = antigravity ]; then continue; fi
        failover_case "$source_agent" "$target_agent"
    done
done

failover_case codex codex conflict
failover_case codex claude no-cross
failover_case claude claude draft
failover_case codex codex draft
failover_case antigravity codex draft
failover_case codex claude draft
failover_case claude claude rollback
failover_case codex codex rollback
