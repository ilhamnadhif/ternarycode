# Native agent conversations

## Plan

1. Keep the current workspace, project, tab and profile identifiers. Use a native conversation in the pane for interactive Codex, Claude Code and Antigravity launches. Use the same native chat for child sessions, delegated work, live AI automations and restored agent tabs. Shell commands and shell scripts keep their terminal. Background jobs run without an interactive window. Preserve unsupported legacy session IDs without starting a process.
2. Use the repository's structured protocol clients for Codex app-server, Claude stream-json and Antigravity ACP. Bind a client to its pane, project, provider and account. Discard stale events when replacing a client. Preserve CLI permission boundaries.
3. Open a new chat directly from Run Agent. Move provider, model, effort and access controls into the composer. Keep session discovery as a separate import action and keep worktree launch accessible. Focus an already open session instead of opening two writers.
4. Persist chat identity and unsent text separately from provider credentials. Resume a selected conversation by its actual provider ID. Keep a local draft out of handoff content. Distinguish same-provider resume from a new conversation on another provider. Only offer capabilities that the selected integration provides.
5. Verify workspace compatibility, startup and failure paths, model selection, switching and session recovery with isolated test data. Run workspace tests and native and Windows lint. Track mocked protocol tests separately from live provider verification.

The HTML scenarios are interaction references. They do not establish live provider support. Changes to the release workflow and publishing are outside this migration.

## Live verification on macOS

`scripts/e2e-native-live.py` opens the debug app and sends real prompts through installed CLIs. Runs consume quota. Each case uses a new temporary Git project, app data directory and transcript. The CLI uses the selected profile's existing login and may persist history. The runner prints the private test directory first. Keep its logs and screenshots local.

```sh
cargo build --locked
python3 scripts/e2e-native-live.py "$PROFILE" --case ask
python3 scripts/e2e-native-live.py "$PROFILE" --case resume
python3 scripts/e2e-native-live.py "$PROFILE" "$DESTINATION" --case switch
python3 scripts/e2e-native-live.py "$PROFILE" "$DESTINATION" --case failover
python3 scripts/e2e-native-live.py "$PROFILE" --case failure --interactive
python3 scripts/e2e-native-live.py "$PROFILE" --case model --model "$MODEL" --effort "$EFFORT"
```

Use exact configured profile IDs and the native picker's model and effort IDs. Only the `failover` case enables automatic switching, with cross-provider handoff enabled only for different providers. It sends a single request and waits for a real limit, the app's automatic switch event, the destination driver and the answer. If the source answers normally the test exits with code 77. This leaves failover unverified. The runner never exhausts a quota deliberately.

`--interactive` gives the user up to 150 seconds per wait to handle approval prompts in the app. No test selects a permission decision.

| Cases | What to check |
| --- | --- |
| `companion` | WebKit sends a prompt to a live Codex session through the local companion, displays tool steps and the reply, and returns from Overview with the desktop draft intact |
| `overview` | Live Codex chat and interactive shell side by side, tab changes, return to the same conversation |
| `ask`, `read`, `edit`, `attachments` | Completed assistant answer, random file content, disk write, image recognition |
| `commands`, `model` | Escape dismisses autocomplete, three providers appear, model and effort stay selected through the reply |
| `plan`, `readonly`, `proposal` | Complete starter text and unchanged project. The proposal case requires the review controls and checks that Edit plan focuses the composer |
| `clarify`, `answer`, `permission` | Question card, answer and follow-up, strict Codex approval controls. No permission is granted |
| `inbox` | Finish a turn while another tab is active. Open the result from Inbox and verify the original pane, answer and cleared badge |
| `inbox-question`, `inbox-permission` | Codex in plan or untrusted mode. Enter opens the question card. Only permission requests offer Approve and Reject. Both cases leave the request unanswered |
| `queue`, `stop`, `continue`, `report` | Follow-up during generation, interruption, new instruction on the same stopped session and formatted output |
| `review`, `review-file`, `failure`, `conflict` | Defective Git diff, the same Git diff exported for file-only review, actual failing Python test, unsaved editor text preserved alongside an external edit |
| `branch`, `compact`, `resume`, `switch` | Compare session identity and recall a random conversation-only label. Check the provider's compaction confirmation separately |
| `disconnect` | Interrupt the private idle Codex or Agy process and verify reconnection with the same draft and conversation. Network connectivity stays unchanged |

A timeout, a blocked sign-in or a pending approval during an unrelated case leaves that case incomplete. Check the failure screenshot and the last recorded state. Never treat previously rendered text or the message sent by the user as the new assistant answer.
