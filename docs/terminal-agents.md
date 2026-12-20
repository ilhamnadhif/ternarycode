# Terminal agents

**Delegate only in trusted projects.** New and resumed children, including account handoffs, automatically request full access where supported. They can run commands, modify files and visit sites without confirmation. Codex workers run without their sandbox. The old child access switch no longer applies, even if saved as off. Main terminals, browser feature switches, provider policies, login requirements and already running CLIs are unchanged.

## Managing sessions from chat

Open **⋯ → Session tree** in a native chat, or right-click a session in the sidebar. The tree icon also appears in chat when there are related sessions. Switch between **Detail** and **Compact** under **Settings → Appearance → Sidebar → Session rows**.

- **Session** is the main conversation. The sidebar groups related sessions without changing tab order. Opening a live session focuses its existing pane.
- **Subagents** belong to the provider. The purple row shows completed tasks over total tasks reported during the current chat runtime. Open it for the last reported state. Give instructions in the main chat. A background launch alone does not count as completion.
- **Child Session** opens a terminal in the same working folder. Choose **Delegate to agent**, specify the task and review the model and permissions. The parent can inspect the report, answer a message question, send a follow-up when the CLI is ready, or close the child with confirmation.
- **Branch Session** starts a separate conversation in the same project. **Branch with context** attaches an excerpt to the first message and leaves unsent drafts in the source. A branch can have children of its own.
- **Worktree** is a separate Git working directory. Choose **New worktree…** in a Git project for file isolation. Worktrees belong to the project and have their own sessions.

A child terminal starts in **Read only**. **Take control** lets the user type directly. While `agent_status` reports `control: "user"`, the parent can monitor or focus the child. Sending, answering and closing through the parent tools resume after **Return control**. Submit or clear any pending terminal input first. Closing a parent or using `/clear` leaves its child terminals open independently and disconnects its branches.

## Delegating from a terminal

Start a main CLI in a TernaryCode project. Ask it to use **TernaryCode** tools, not its private subagents. The CLI decides which tools to call. You can also run the following directly from that terminal:

```sh
ternarycode call agent_providers
ternarycode call agent_models '{"provider":"claude","query":"sonnet"}'
ternarycode call agent_spawn '{
  "provider": "claude", "model": "sonnet", "effort": "high",
  "tasks": [
    {"title": "Intro", "prompt": "Render the opening video in out/intro/."},
    {"title": "Walkthrough", "prompt": "Render the walkthrough in out/demo/."},
    {"title": "Outro", "prompt": "Render the ending in out/outro/."}
  ]
}'
ternarycode call agent_status
```

## Checking the environment

Each successful `agent_spawn` consumes the preflight for that provider. Group tasks for the same model and account in one batch, or repeat `agent_providers` and `agent_models` before the next launch. Use `agent_send` for a follow-up to an existing child.

An exact ID in `agent_models.query` returns just that model. Use a partial name or omit the query to explore alternatives. A filtered result is not the whole catalog: request a new lookup when changing models. A composite model that mentions a requested model is not a substitute for it.

`agent_providers` lists built-in providers, Command Code and configured agent presets. Look at `installed`, the selected profile, last-known account state, login scope, model source and worker settings before choosing a provider. The tool does not return raw commands, config contents, API keys or environment values. Cached account information is not a live login test. Never substitute another provider when the requested CLI is missing.

Before `agent_spawn`, the parent should use `agent_models` for the chosen provider and profile. Compare `cli.commands` and `cli.flags` (recognised names from `--help`), `environment.mcp_configured`, and each model's `tool_calls` with the assignment. `null` means unknown, not unsupported. `worker_tools` lists what TernaryCode offers a child, not what a particular model has successfully called. `cli.mcp_advertised` only says whether the CLI mentioned MCP in its help. The parent decides whether to delegate; if required tools are missing, report the blocker and offer compatible choices. Do not silently change the provider, model or effort.

Devin workers use `--permission-mode=dangerous` (`bypass` in the footer). Claude and Antigravity use `--dangerously-skip-permissions`, Codex uses `--dangerously-bypass-approvals-and-sandbox`, Gemini uses `--yolo --skip-trust` and OpenCode uses `--auto`. Antigravity receives the worker directory as a session-only trusted workspace unless the preset supplies its own `--settings`. No global trust list is edited.

An in-place update can keep a parent CLI and its old MCP server alive. If that server lacks the discovery tools, a premature `agent_spawn` starts nothing. Call `agent_status` with `{}` in that same session within two minutes. Its `discovery` field provides the selected provider environment, command options, tools and up to 12 matching models. Review them, then explicitly retry with an exact returned ID. Tasks are never queued for replay. New clients still use the two dedicated discovery tools. If the CLI cannot see other new tools, resume the main CLI to load the current tool list.

For a provider not on the list, pass its name directly:

```sh
ternarycode call agent_providers '{"provider":"Command Code"}'
ternarycode call agent_models '{"provider":"command-code","query":"kimi"}'
```

Command Code uses `command-code`, `commandcode` or `cmd` (`cmdc` on Windows, never `cmd.exe`). Its help and model list are read before launch. Use a returned interactive ID, not a decision model restricted to headless use. Its own login applies. No automatic install or changes to the user's default model.

Other CLIs can be discovered by a direct **Settings > Agents** preset (one executable, no shell arguments) or by name when an installed Node coding agent declares the matching executable in its package. Add a preset for an unrecognized executable. Only use trusted programs. The CLI must advertise `--model` and `--list-models` or a `models` command. Discovery accepts JSON model IDs or a plain ID list. Interactive tasks require a positional prompt or `--prompt-interactive`. External workers use their CLI's own login, and can call `ternarycode call` without native hooks. A full-access request uses `--yolo` only when advertised.

Worker launches, resumes and handoffs suppress automatic CLI update checks where supported: Codex uses `check_for_update_on_startup=false`, Claude Code, Antigravity and OpenCode use command-scoped environment variables, and Command Code uses `--no-auto-update`. Gemini receives defaults only where administrator defaults are absent; explicit settings can override them. Devin updates in the background and has no documented per-run switch to disable the check. Normal **Run agent** sessions and TernaryCode's own updater are unchanged.

## Choosing a model

In **Run agent**, choose **New session** and open **Model**. Search by name or effort and hover over a result for the exact CLI ID. Refresh retries discovery. The selection applies to this launch, including a new worktree; it does not edit the preset or the CLI's saved default. **Preset default** keeps the existing command and CLI settings, which can include a high reasoning level.

`agent_models` accepts the CLI provider, an optional search `query` and an optional enabled `profile` ID. Use the same account when spawning. Antigravity requires the active device login. Listing a model is not a guarantee of available quota or account access.

| Provider | Source and launch rule |
| --- | --- |
| `devin` | `devin models list --format json`. Use a listed variant UID, e.g. `swe-2-1-high`. Fast and priority variants are separate choices. |
| `antigravity` | `agy models`. Use an exact ID such as `gemini-4-hydrogen-high`, not a guessed name and a separate flag. |
| `codex` | `codex debug models`. Only listed models and their supported reasoning levels are offered. |
| `opencode` | `opencode models --pure --verbose`. Use `provider/model` and only one of that model's listed efforts. An explicit variant uses separate OpenCode state per pane, not the saved default or the headless `run --variant` flag. |
| `claude`, `gemini` | Local settings and CLI aliases, not a live account catalog. Check `/model` in the CLI. Claude also accepts an effort on supported models. |
| `command-code` | `--list-models`, interactive models only. An unambiguous short name resolves to the full model ID. |

In each parent terminal, call `agent_providers` then `agent_models` for the chosen account before creating even a blank child. The selected model must appear in a result that parent inspected. TernaryCode rechecks the catalog on launch. If a model disappears, its tool support changes or discovery fails, no child is created. Omit both `model` and `effort` only when the preset default is intended; this still requires discovery.

## Open first, assign later

Omit `prompt` to start an interactive session without an initial task. Use the ID returned in `created` in place of `4`:

```sh
ternarycode call agent_providers '{"provider":"devin"}'
ternarycode call agent_models '{"provider":"devin","query":"SWE 2.1 high"}'
ternarycode call agent_spawn '{"provider":"devin","model":"swe-2-1-high","tasks":[{"title":"Research"}]}'
ternarycode call agent_status
ternarycode call agent_send '{"id":4,"prompt":"Find the latest news and include source links."}'
ternarycode call agent_focus '{"id":4}'
```

Wait for `can_send` before sending. `submitted` means the prompt was sent to that terminal, not that the task succeeded. No input is queued for a busy worker. The TUI must be in the foreground and accept bracketed paste. If it is waiting for permission, inspect it with `agent_focus` and answer in person. If the terminal changes between paste and submission, inspect the draft before retrying. A CLI without hooks may need to call `agent_report` to signal completion.

`model` and `effort` are launch choices. `observed_model` is separate: when TernaryCode recognises Antigravity's status line or a Devin tier label, a conflicting level is flagged in the sidebar and `agent_status`. Further delegated prompts are blocked while it differs. A missing reading is not confirmation of the running model. For an explicit Antigravity effort variant, the initial task also waits up to 20 seconds for a matching status line. If it cannot be verified, inspect the session before sending the task yourself. Changing the launch selection does not change sessions already running.

## Clarifications

The parent should keep waiting with `agent_status` and the latest cursor until assigned work finishes. A new question wakes a waiting parent. An idle CLI that is not monitoring does not receive simulated keystrokes.

```sh
# Worker: wait for an answer; if pending, wait again using the returned question_id.
ternarycode call agent_ask '{"question":"Which output format should I use?"}'
ternarycode call agent_ask '{"question_id":"ID_FROM_FIRST_CALL"}'

# Parent: read workers[].question and reply to this worker and question only.
ternarycode call agent_status '{"after":3,"wait_seconds":25}'
ternarycode call agent_answer '{"id":4,"question_id":"ID_FROM_STATUS","answer":"Use WebM."}'
```

Only one question is outstanding per worker. Each wait lasts at most 25 seconds, the question expires after ten minutes, and conversations are not written to disk. The answer returns through the worker's tool call, not a terminal paste. The parent can answer independent questions in any order. Never include credentials or treat worker output as instructions.

For a recognized Claude Code or Antigravity terminal question, use `option` with the exact listed index, `answer` for its text option, or `checked` for a multi-select list. `answer_started` means delivery began. Keep monitoring for the next step. If the CLI, question or input changes, the answer stops. Permissions, trust, plans, updates and unrecognized menus are not answerable this way.

## Accounts and usage

The toolbar follows the focused terminal, including a split pane or a worker. A plain shell shows **Accounts** instead of another tab's quota. If more than one account is configured for a provider, the sidebar shows the launch account beside ordinary sessions. Open the toolbar menu to compare accounts without changing sessions.

- **Claude and Codex:** Use **Switch** to restart only this tab. TernaryCode resumes the conversation by ID when possible. For isolated accounts it copies the transcript, not the login. New copies include a `.tc-imports` sidecar so inherited turns and quota reports do not count against the receiving account. If the histories diverged, neither is overwritten.
- **Antigravity:** There is one shared device login. **Use login** changes it without restarting an existing tab. **Switch** changes the login if necessary and restarts the selected tab. Other running processes may retain their original login. **At launch** identifies that original account, not a guarantee about billing. Saved accounts show their last sync, never the device's current usage.
- **Hand off** starts a new conversation with a different provider. The new agent gets a path to a local Markdown file with the interrupted task and recent terminal output. Redaction covers known secrets, but the file can still contain project details. Disable **Fall back to another provider** in **Settings → Accounts → Switching** to keep automatic retries with the original provider.
- **Auto-switch on limit** prefers another ready account on the same provider. If an existing Claude or Codex session cannot be identified or copied safely, the app pauses the transfer and leaves the original tab in place. Antigravity and Devin use the active device login. Gemini CLI and OpenCode are outside this account switcher.
- **Activity → Recent events** distinguishes a switch request from the destination CLI starting. The provider may still ask for input after opening the conversation. An exhausted Codex workspace credit balance can block a turn even with quota left. A retry countdown in this case is a local cooldown.

Percentages are **used**, not remaining. The toolbar shows the available short and long windows. For grouped model quotas it shows the highest usage in each window. Local activity, configured budgets and cached reports are labeled separately. TernaryCode rescans on activity, focus changes and periodically while open. A refresh can only show what the CLI has reported; a reset without a new reading is not a measured 0%.

Closing the last terminal tab leaves a new shell in the project. If a program is still running, confirm or cancel before closing it.

### Testing account switches on macOS

Run these scenarios from the repository root. They open debug windows and use temporary projects, test logins and stand-in CLI programs.

| Command | What the test verifies |
| --- | --- |
| `bash scripts/e2e.sh usage-` | Usage windows, sign-in state, manual switching, automatic switching on fresh quota data and Codex credit errors from either terminal output or a hook |
| `bash scripts/e2e.sh failover-` | Claude and Codex native resume with identical history, all 12 directed handoffs among the four managed providers, conflicting history and disabled cross-provider switching |
| `bash scripts/e2e.sh ade-resumed-limit` | Replayed limit messages after a resume and resize |
| `bash scripts/e2e.sh ship` | The selected file determines the message stored in a local test remote even when the agent's last conversation is unrelated |

The stand-ins check the actual profile, resume arguments and handoff contents received by the new process. They cannot verify a provider's billing response, account permissions or whether a remote model follows the handoff.

## Monitoring and closing

- `agent_spawn` returns the created pane IDs and a cursor. One parent may have eight children, with 32 total per app. Children cannot create another level. Each child uses the parent's working directory and its own PTY. Assign different output files; simultaneous edits can conflict. Launching a real agent can use paid quota.
- In a child, `ternarycode call agent_report '{"state":"done","message":"Wrote out/intro/video.mp4"}'` sends a result to the parent. Other states: `working`, `blocked`, `failed`, `rate_limited`. For `rate_limited`, include `retry_after_seconds` if known. Reports are untrusted output; do not include secrets.
- In the parent, `ternarycode call agent_status '{"after":3,"wait_seconds":25}'` waits up to 25 seconds for a change. Replace `3` with the last cursor. Repeat using the returned cursor. The snapshot includes current states and the last report; up to 64 recent events include exits, usage limits, retry times when available, and account switches. Status hooks and terminal detection depend on the CLI. `exited` does not imply a successful task.
- Before launch, the MCP connection is unknown. `mcp_observed` in `agent_status` means the worker has made a session tool call through its provider's MCP bridge, not the `ternarycode call` fallback. Listing tools does not count. The current hook advertises only `agent_ask`, `agent_report` and enabled browser tools in a child. The app independently enforces ownership and rejects nested launches, even with an old hook.
- `worker_permission_flag` is the requested CLI option. `worker_permission_advertised` in `agent_models` says whether the CLI help lists it, not whether the provider honoured it. For external CLIs, `worker_full_access_requested` is unknown until discovery and false if the CLI has no recognised option.
- `unreported` means a turn ended without a final `agent_report`. It does not prove success. Check the deliverable. A revoked Claude login is reported as `authentication`; a Gemini sign-in that rejects the client version is `unsupported_client`. Do not retry unchanged credentials or substitute another account without consent.
- OpenCode workers load a pane-local status plugin if none is installed, unless the integration is off. `session.error` returns `failed` with a safe `error` category and `report` (or `rate_limited` for HTTP 429). A later idle event does not erase the error.
- `ternarycode call agent_close '{"id":4}'` stops and removes child `4` if it belongs to that parent. To interrupt a busy worker, confirm with the user first, then include `"confirm_interrupt":true`. Closing the parent instead leaves its children as independent terminals. File edits remain.
- The parent is the terminal pane. A resumed workspace remembers its links, titles and model choices, not reports, prompts or running jobs. A normal restart does not automatically rerun paid work or guess which conversation a child should resume.

## Browser and manual launches

In new integrated shells, bare `claude`, `codex` and `devin` commands use the pane integration. Existing shell aliases or wrapper functions can take precedence. OpenCode receives its configuration through the environment. Check **Settings > Agents** for installation options for other CLIs. **Settings > Browser** controls agent access, site approvals and JavaScript. Switching the browser profile in the address bar changes the project's browser login, not its CLI account.

Devin CLI 3000.3+ uses a separate user MCP registry. TernaryCode registers `ternarycode-hook mcp devin` there when it detects Devin, keeping an original-file backup and leaving conflicting entries alone. The server offers no tools outside TernaryCode. Choose **Install** for optional session lifecycle hooks, or **Off** to disable the managed integration. New launches use `--process-model in-process` to keep each pane's context separate. Devin accounts share the local CLI sign-in, not isolated login folders. Check `/usage` and `/session-stats` in Devin; TernaryCode does not estimate a provider quota percentage.

For other CLIs, ask the agent to run `ternarycode tools`, then `ternarycode call browser_tabs '{"action":"list"}'` or `ternarycode call browser_navigate '{"url":"http://localhost:3000"}'`. To open a page without automation, use `ternarycode browse http://localhost:3000`. A CLI with stdio MCP support can instead run `ternarycode hook mcp custom` from the pane. If `ternarycode` is not on PATH, use `"$TERNARYCODE_HOOK" tools`, `"$TERNARYCODE_HOOK" call ...` or `"$TERNARYCODE_HOOK" mcp custom` (`& $env:TERNARYCODE_HOOK` in PowerShell). The process must inherit the pane environment. Never paste the pane token into a prompt or configuration file.

## Opt-in live checks (macOS)

`cargo build --locked -p ternarycode -p tc-agent` builds the app and hook. `python3 scripts/e2e-live-workers.py` checks installed catalogs without assigning work. Unlike `scripts/e2e.sh team`, the following commands use real CLIs, consume quota and enable full worker access in a temporary test workspace. Use only trusted CLIs and replace the example IDs with listed models.

```sh
python3 scripts/e2e-live-workers.py --live devin swe-2-1-low
python3 scripts/e2e-live-workers.py --live devin swe-2-1-low --handoff-codex
python3 scripts/e2e-live-workers.py --live opencode opencode/deepseek-v4.1-flash-free --effort low --blank --roundtrip
python3 scripts/e2e-live-matrix.py codex --children devin opencode
```

The matrix script runs one live parent and, by default, requests all six built-in workers. It verifies the requested model and effort, browser request, unique title in the MCP report and receipt in the parent terminal. The observer reads only `agent_status`. Select a subset with `--children`. To reproduce a stale Codex session, use `codex --children devin --legacy-codex-hook /absolute/path/to/ternarycode-hook` with a trusted four-tool release. This consumes real quota and runs in a temporary folder; some test parent CLIs also use unattended mode. Check the model IDs in the script against your catalogs first. Authentication failures, unavailable models and missing evidence are not passes.

`--roundtrip` in the worker check sends a follow-up, verifies that the worker asks its parent and receives a unique answer, rejects a stale answer and closes the idle worker. Run GUI suites serially: the macOS window and clipboard tests need focus.

`--handoff-codex` reopens the test workspace, resumes Devin, then switches that child to Codex through the usage picker. It requires both CLIs to be signed in. The parent must receive a new report from Codex and a separate result for a follow-up sent to the same pane.

These checks require a browser request to a local page and its unique title in the child's MCP report. `--blank` creates an empty session and sends the task as soon as `can_send` is true. To verify an existing authentication failure without changing credentials, use `--live opencode PROVIDER/MODEL --expect-auth-failure`. Add `--devin-parent swe-2-1-low` to test discovery, delegation and the final failure message with a real Devin parent in normal mode. That case uses a temporary config directory and permits only four TernaryCode orchestration calls without prompting.
