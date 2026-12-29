# Native agent sessions

**Delegate only in trusted projects.** Children use provider permissions capped at standard access. Browser navigation follows the normal site rules. The main session keeps its own settings.

Managed native tasks run without interactive approval cards. Codex uses `never` for approval within its assigned sandbox unless the parent requires the stricter `untrusted` policy. Claude uses `dontAsk` outside Plan mode. If a driver still requests extra access, TernaryCode stops that turn and reports `permission_required` to the parent. Questions about the task go to the main agent.

## Who manages delegation

Choose the mode under **Settings → General → Delegated agents** before opening a new main chat. The driver keeps its mode for the connection. Existing managed children, workers and branches cannot opt into provider orchestration.

- With **Provider subagents** off, the main session manages all TernaryCode assignments. The app requests that Codex and Claude Code disable native delegation at launch. A child can ask its parent for help and report results. If a managed worker reports a nested launch or requests permission, its driver stops and the parent receives an error. Automatic recovery is disabled for this failure. Check for provider background work before starting a replacement.
- With **Provider subagents** on, the provider manages its own tasks. A main Claude Code chat can use [workflows](https://code.claude.com/docs/en/workflows) when supported by the installed CLI and account. This setting permits workflows. It does not start one or change reasoning effort. TernaryCode hides delegation tools and rejects management calls on the connection.
- **Effort limit** defaults to on. A known main chat tier caps the requested and configured effort of a managed child. A High parent can delegate High or lower. An incompatible or unresolved selection is held before the prompt is sent. In status, compare requested `effort` with `session_effort`. Neither proves the provider's internal computation. This ceiling does not control individual agents inside a provider workflow.
- **Monitored workers** allows assignment to drivers such as Antigravity that lack preventive launch controls. Detection depends on provider events. It is disabled by default. CLI flags and event monitoring cannot guarantee isolation from subprocesses launched by a shell. Review the worker sandbox separately.

Open **Agents** to inspect read-only results. The Claude driver uses [task events](https://code.claude.com/docs/en/agent-sdk/typescript) to link children by reported IDs. An asynchronous launch receipt leaves a workflow in progress. A summary without per-agent telemetry cannot establish the number, cost or status of individual agents. Reported child tokens are display data and are never added to the parent's aggregate a second time.

**Agents → Stop all delegated tasks** cancels queued work and interrupts managed child chats. Stopping the main turn also interrupts those assignments. This does not reverse changes, stop independent terminal processes or confirm that a remote workflow ended. The parallelism, recovery and daily cost settings apply to managed assignments. A preview includes `estimated_batch_usd`, `daily_remaining_usd` and `estimate_over_daily` when available. Estimates do not reserve funds.

## Isolated assignments and workflows

With `isolation` set to `auto` (the default), TernaryCode decides where to run each task independently.

- A read-only Codex task uses the parent's current folder, including local changes. Set `sandbox` to `read_only` for inspections. With inherited permissions, TernaryCode also recognizes common English and Indonesian audit requests. For a review that includes fixes, use `workspace` within the parent's permission limits.
- Write-capable tasks, blank chats and providers without a supported read-only sandbox get a separate Git worktree at committed HEAD. Use **Agents → View child chat** to access its worktree. Terminal parents without an Agents menu keep their workers in the sidebar. Uncommitted files, ignored files and setup commands stay out of the checkout.
- Outside Git, automatic tasks use the parent folder. TernaryCode schedules managed writers in the same shared project one at a time. Readers can run concurrently. Use dependencies when an audit must wait for a writer. The scheduler cannot prevent edits by a human, the parent or an external process.
- A task's `isolation` overrides the batch setting. Use `worktree` for a clean snapshot, including read-only reviews, or `shared` to use the current files explicitly. A required worktree or `verify.changes` needs Git with a local branch and commit. A failed checkout stops the launch. TernaryCode does not initialize Git or commit files automatically.

The **Agents** panel shows the working folder, branch and starting commit for isolated tasks. Use **Copy Path** to locate the files. Inspect `isolation`, `cwd`, `worktree` and `shared_without_git` in `agent_status`. A completed task has reported its result and passed any requested checks. Review the actual files and cross-task behavior before treating the work as integrated. When an idle native parent misses a result, it can receive a follow-up for the same request. Stopping the parent or changing the request cancels that follow-up.

Right-click a worktree and select **Merge into…**. The dialog warns about overlapping paths, checks committed branches with Git's three-way merge engine, and offers **Commit & Merge** for uncommitted work. Review the files before committing. Integrate one result at a time. If the target conflicts, resolve the conflict on the worktree branch first. Keep the target clean. The final check uses `git merge-tree --write-tree` and stops on an error. A merge uses the checked commit in a new terminal. Closing the chat leaves the checkout available for review and removal.

In **Agents**, select a task to inspect its dependencies and result. **View child chat** opens a read-only tab. Ask the main agent to pause or resume queued tasks. An arrow such as **#4 → #6** means that task 6 needs task 4's successful report.

The workflow map shows the direction of each dependency. Select a row to inspect the task. Use the split icon on another row to compare reports and recent activity. On narrow windows the comparison stacks vertically. A successful report from a prerequisite passes text to its dependents. File changes stay in the original checkout.

### Test and merge

Commit the worker's changes and keep both checkouts clean. In **Merge into…**, select **Test before merging**, enter a test command such as `cargo test --locked` and click **Test & Merge**. TernaryCode creates a temporary checkout of the combined commit and runs the command directly there with your local permissions. Only test trusted code. The checkout shares Git storage and does not include ignored dependencies from your working directory.

A failed test, a 15-minute timeout, changes to tracked test files or a change to either branch stops integration. After a successful check the target advances to the tested commit. For an eligible completed agent you can also select **Remove clean agent checkout after success**. Cleanup keeps the branch and skips checkouts with drafts, other sessions, dependents, uncommitted work or ignored files.

### Example batch

Run discovery first. This example opts in to task-based routing for two read-only reviews. The second worker receives the first worker's report as data. Each worker sees a separate checkout of the original commit.

```sh
ternarycode call agent_providers '{"provider":"codex"}'
ternarycode call agent_models '{"provider":"codex"}'
ternarycode call agent_spawn '{
  "provider":"codex",
  "isolation":"worktree",
  "tasks":[
    {"title":"Inventory","route":"simple","sandbox":"read_only","retries":1,
     "prompt":"Identify the modules that read saved workspaces. Report their paths."},
    {"title":"Review","route":"review","sandbox":"read_only","depends_on":[1],
     "prompt":"Review the listed modules for compatibility problems. Report findings."}
  ]
}'
```

- `depends_on` uses one-based positions within this batch. Only unique earlier tasks with prompts are valid. The scheduler waits for successful reports and idle workers. A failed, missing or unreported prerequisite cannot release its dependents. Keep prerequisite sessions open. Results do not automatically merge changes or copy files.
- For a later batch, use `"after":[4]` to wait for open child ID 4 of the same parent. Use the ID from `agent_status`. You can combine both kinds of dependency. Run provider and model discovery before each new batch.
- Add `"verify":{"files":["notes.md"],"report_contains":"Reviewed","changes":true}` to a task to check its output after the turn ends. Each field is optional. Files must be nonempty, relative to the child's working directory and free of symbolic links. The report check is a literal substring. Change detection requires a dedicated worktree and compares it with its starting commit. A failed check blocks the task. Inspect the reason and send a follow-up to correct the output. These checks do not run project tests.
- `route` selects a compatible model from the inspected catalog on the selected provider. The strategies are `simple`, `research`, `implementation` and `review`. Use `auto` to pick a strategy from prompt length and English or Indonesian keywords. These strategies rank model families and supported effort levels. Use a batch-level `model` and optional `effort` for an exact choice. Combining an exact model with routing is rejected.
- `sandbox` defaults to `inherit`. A parent in Plan mode passes the planning restriction on to the child. Codex also supports `read_only` (Plan) and `workspace` (workspace writes with network disabled). Strict Codex approval settings take precedence. Claude and Antigravity use their provider permission modes. A worktree shares Git storage with its repository and does not provide an OS security boundary.
- `retries` defaults to zero. Use 1 or 2 only for work safe to repeat. After a transient connection error the retry waits two seconds, then four seconds on a second failure. Quota, authentication and permission failures need attention. A retry can repeat a tool call and consume quota.
- `budget.usd` covers the child session including follow-ups. The app sends an interrupt at the first reported usage at or above a threshold and blocks new submissions. Reporting can be delayed, partial or unavailable, so usage can exceed a threshold. For a USD limit outside Claude, set a positive `budget.usd_per_million` blended rate or configure the default in Settings. The estimate uses total tokens. Provider cost takes precedence when available. This control cannot guarantee a billing cap.
- The workspace checkpoint includes pending assignments, edges, permission settings, retry counts, usage and the last report. Known profile secrets are scrubbed. Keep secrets out of prompts and reports. By default, review unsent tasks after restart and ask the parent to resume them. Inspect interrupted work before sending another turn.

### Scheduling and recovery

Open **Settings → General → Delegated agents**. The default allows eight parallel assignments across projects. Choose 1–32. Each parent can run eight assignments at once. Extra work waits for a slot. Up to 32 assignments can be running or queued across the app. Idle chats and completed reports use no slots. Tasks that need exclusive access to the same folder still run in sequence. A queued task needs an open parent and successful, idle prerequisites.

Automatic recovery requires both **Recovery** in Settings and `"resume":true` on the original task. To restart a turn interrupted while running, it also needs a remaining retry. For example, `"retries":1` allows one retry across provider failures and restarts. Work paused by the parent stays paused. Only enable recovery for tasks that can safely repeat earlier operations. A checkpoint can miss a side effect that already happened.

The daily cost limit resets at local midnight. Zero disables the limit. Usage from closed workers still counts. A daily USD limit requires an estimated rate for new assignments. Unpriced tokens are shown separately when no cost or estimate is available. At the limit, the app interrupts active work and pauses pending tasks. Review paused tasks before resuming them when the limit clears. Delayed usage reports can allow overspending.

### Preview and templates

After discovery, preview an assignment without launching workers or creating worktrees.

```sh
ternarycode call agent_spawn '{"provider":"codex","template":"investigate","input":"lost workspace tabs","preview":true}'
```

Inspect each task’s proposed workspace, sandbox, model, effort, dependencies, expected tokens, budget settings and usage. Token estimates use prompt size and a fixed allowance per strategy. Supply a positive `expected_tokens` on a task to override the estimate. Cost estimates use your blended rate. Preview checks repository and branch prerequisites without creating a checkout or running a model. Launch can still fail if the working directory is missing from the commit or a branch name conflicts. Omit `preview` to launch.

`investigate` locates relevant code, then investigates it. `double-review` runs two independent reviews followed by a synthesis. Both use read-only mode on Codex. To define a reusable workflow, close the app and add an entry under `delegation.templates` in `settings.json`, preserving existing settings. Each step accepts the same fields as a task. The literal placeholder `{{input}}` is replaced in prompt text.

```json
{
  "delegation": {
    "templates": {
      "triage": [
        {"title":"Triage","prompt":"Identify likely causes of {{input}}. Report the evidence.","route":"auto","sandbox":"read_only"}
      ]
    }
  }
}
```

## Managing sessions from chat

**Agents** appears beside search when the chat has active or past tasks. Select a task under **Active** or **History** to read its details. Switch between **Detail** and **Compact** under **Settings → Appearance → Sidebar → Session rows**.

- **Session** is the main conversation. The sidebar groups related sessions without changing tab order. Opening a live session focuses its existing pane.
- **Subagents** belong to the provider. Codex reports receiver threads, Claude Code reports Agent or Task calls and background notifications, and ACP providers can identify task tools by name. The panel shows only the activity, model and results available from that provider. A background launch alone does not count as completion.
- **Child Session** runs in the workspace chosen for its task. Ask the main agent to delegate the task. Branches and child sessions cannot start TernaryCode subagents. Open the task in the main conversation for recent activity, the latest question and answer, and the last report. Use the arrows to move between tasks.
- **Branch Session** starts a separate conversation in the same project. **New branch session** attaches an excerpt to the first message and leaves unsent drafts in the source. Only the main chat can create branches. Older nested branches appear alongside the other branches of that chat. Only the user can create a branch or send messages to it. The branch stays editable in its own tab. The user can stop a turn there.
- **Worktree** is a separate Git working directory. Choose **New worktree…** in a Git project for file isolation. Worktrees belong to the project and have their own sessions.

Child sessions are read-only on desktop and mobile. This governs chat controls. File access still follows the assigned sandbox. The main agent handles follow-ups and questions. If it needs your decision, it asks in the main chat. Extra permission requests from managed native children stop the turn and are reported to the parent. Closing or resetting the parent closes inline children. Any surviving child tabs remain read-only after restart.

### Answering a question

Choose a suggested response or type in **Other answer (optional)** and press Enter. For a multiple-choice question that allows several answers, you can include your own text alongside the checked options. On a card with several questions, Enter moves to the next unanswered question or submits the completed answers. The field has its own draft.

Select **Edit** on a queued prompt to reopen it in the main composer. You can preview images, paste a replacement, change attachments and edit text. Saving keeps the prompt in place. Cancelling keeps the original. Both actions restore your separate draft.

**After reply** means your follow-ups are waiting for the question. When the agent finishes processing your answer successfully, the queue sends one follow-up at a time in order. Dismissing a reply card also releases that wait. A successful retry or automatic account continuation can resume a queue held by a failed turn. **Stop** keeps the remaining messages paused until you choose **Resume queue**.

## Restoring a chat after restart

TernaryCode reloads recent messages from the selected account’s local session log. The workspace keeps draft text, queued text, attachment paths, and recent display metadata. Review the messages under **Queue paused** and choose **Resume queue** to continue. Interrupted tools and approval prompts do not resume automatically.

Keep files attached to drafts and queued messages in place until you send them. For sent images, the desktop app can recover PNG, JPEG and WebP data embedded in Codex and Claude Code logs. Recovered images are kept locally in the app’s `chat-attachments` directory. A path typed into a message is insufficient to recover a file.

History previews are bounded to 120 provider items. For Codex and Claude, the reader scans up to 64 MiB from the end of the log and keeps up to 32 MiB of selected records. The workspace stores activity summaries and turn metrics for recent rows. Full tool output and diffs depend on the provider log.

## Delegating from the main session

Ask the main agent to use **TernaryCode** tools. The following example shows the calls the parent makes from its authenticated session.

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

Each successful `agent_spawn` consumes the preflight for that provider. Group tasks for the same model and account in one batch, or repeat `agent_providers` and `agent_models` before the next launch. Use `agent_send` for a follow-up and `agent_answer` for a pending question. Only the direct parent can call `agent_queue` with a child `id` and an `action` of `pause` or `resume`. Pause applies to unsent work. Check the issue and dependencies in `agent_status` before resuming.

Use `agent_models.query` for a model name or ID. Omit it to list all models. An exact ID returns just that model. If `matched` is zero and `total` is positive, the filter missed every name. Catalogs with up to 12 models return all entries in this case. For larger catalogs, retry without the filter or search by name. Check `worker_tools` separately for task capabilities.

`agent_providers` lists Codex, Claude Code and Antigravity. Explicit lookups can inspect other executables. Only providers with `native_chat: true` can start children. Look at `installed`, the selected profile, last-known account state, login scope, model source and worker settings before choosing a provider. The tool does not return raw commands, config contents, API keys or environment values. Cached account information is not a live login test. Never substitute another provider when the requested CLI is missing.

Before `agent_spawn`, the parent should use `agent_models` for the chosen provider and profile. Compare `cli.commands` and `cli.flags` (recognised names from `--help`), `environment.mcp_configured`, and each model's `tool_calls` with the assignment. `null` means unknown, not unsupported. `worker_tools` lists what TernaryCode offers a child, not what a particular model has successfully called. `cli.mcp_advertised` only says whether the CLI mentioned MCP in its help. The parent decides whether to delegate; if required tools are missing, report the blocker and offer compatible choices. Do not silently change the provider, model or effort.

An in-place update can keep a parent CLI and its old MCP server alive. If that server lacks the discovery tools, a premature `agent_spawn` starts nothing. Call `agent_status` with `{}` in that same session within two minutes. Its `discovery` field provides the selected provider environment, command options, tools and up to 12 matching models. Review them, then explicitly retry with an exact returned ID. Tasks are never queued for replay. New clients still use the two dedicated discovery tools. If the CLI cannot see other new tools, resume the main CLI to load the current tool list.

## Choosing a model

Use the model picker in the chat composer for a main session. For a child session, tell the main agent which provider, account, model and effort to use.

`agent_models` accepts the CLI provider, an optional search `query` and an optional enabled `profile` ID. Use the same account when spawning. Antigravity requires the active device login. Listing a model is not a guarantee of available quota or account access.

| Provider | Source and launch rule |
| --- | --- |
| `antigravity` | `agy models`. Use an exact ID such as `gemini-4-hydrogen-high`, not a guessed name and a separate flag. |
| `codex` | `codex debug models`. Only listed models and their supported reasoning levels are offered. |
| `claude` | Local settings and CLI aliases, not a live account catalog. Check `/model` in the CLI. Claude also accepts an effort on supported models. |

In each parent session, call `agent_providers` then `agent_models` for the chosen account before creating even a blank child. The selected model must appear in a result that parent inspected. TernaryCode rechecks the catalog on launch. If a model disappears, its tool support changes or discovery fails, no child is created. Omit both `model` and `effort` only when the preset default is intended; this still requires discovery.

## Open first, assign later

Omit `prompt` to open a child session without an initial task. Use the ID returned in `created` in place of `4`:

```sh
ternarycode call agent_providers '{"provider":"antigravity"}'
ternarycode call agent_models '{"provider":"antigravity","query":"hydrogen low"}'
ternarycode call agent_spawn '{"provider":"antigravity","model":"gemini-4-hydrogen-low","tasks":[{"title":"Research"}]}'
ternarycode call agent_status
ternarycode call agent_send '{"id":4,"prompt":"Find the latest news and include source links."}'
ternarycode call agent_focus '{"id":4}'
```

Wait for `can_send`. A submission starts a turn in the existing child chat. Check the result with `agent_status` and inspect the deliverable. A busy child cannot accept a follow-up.

The parent can send the initial task once the driver is ready and its selection matches the requested model and effort. For example, Antigravity can expose `gemini-4-hydrogen-low` as `gemini-hydrogen` with a separate `low` effort. A different effort or an ambiguous generation blocks the assignment. Inspect the child after a timeout or mismatch before sending another request.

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

## Accounts and usage

The toolbar follows the focused tab, including a split pane or a worker. A plain shell shows **Accounts** instead of another tab's quota. If more than one account is configured for a provider, the sidebar shows the launch account beside ordinary sessions. Open the toolbar menu to compare accounts without changing sessions.

- **Claude and Codex:** Use **Switch** to restart only this tab. TernaryCode resumes the conversation by ID when possible. For isolated accounts it copies the transcript, not the login. New copies include a `.tc-imports` sidecar so inherited turns and quota reports do not count against the receiving account. If the histories diverged, neither is overwritten.
- **Antigravity:** There is one shared device login. **Use login** changes it without restarting an existing tab. **Switch** changes the login if necessary and restarts the selected tab. Other running processes may retain their original login. **At launch** identifies that original account, not a guarantee about billing. Saved accounts show their last sync, never the device's current usage.
- **Hand off** starts a new conversation with a different provider. The new agent gets a path to a local Markdown file with the interrupted task and recent chat history. Redaction covers known secrets, but the file can still contain project details. Disable **Fall back to another provider** in **Settings → Accounts → Switching** to keep automatic retries with the original provider.
- **Auto-switch on limit** prefers another ready account on the same provider. If an existing Claude or Codex session cannot be identified or copied safely, the app pauses the transfer and leaves the original tab in place. Antigravity uses the active device login.
- **Activity → Recent events** distinguishes a switch request from the destination CLI starting. The provider may still ask for input after opening the conversation. An exhausted Codex workspace credit balance can block a turn even with quota left. A retry countdown in this case is a local cooldown.

Percentages are **used**, not remaining. The toolbar shows the available short and long windows. For grouped model quotas it shows the highest usage in each window. Local activity, configured budgets and cached reports are labeled separately. TernaryCode rescans on activity, focus changes and periodically while open. A refresh can only show what the CLI has reported; a reset without a new reading is not a measured 0%.

Closing the last terminal tab leaves a new shell in the project. If a program is still running, confirm or cancel before closing it.

### Testing on macOS

Build with `cargo build --locked -p ternarycode -p tc-agent`. Run `python3 scripts/e2e-worktree-conflicts.py` for real Git checks. Add `--ignored` to check that the merge dialog protects ignored local files. Add `--tested` to verify that a failing command preserves the target and a passing command integrates the tested commit. The following live tests require a signed-in local Codex CLI with GPT-6 Luna and consume quota. They use isolated application data, temporary repositories and the installed CLI.

- `python3 scripts/e2e-live-orchestration.py` checks routing, parent queue control, restart, result propagation and read-only tabs.
- Add `--recover` to terminate one test-only Codex process and verify a retry and a usage limit.
- Run the same script with one of `--crash`, `--gates`, `--daily` or `--cleanup` to check crash recovery, a missing result across batches, daily limits or cleanup after a tested merge.
- `python3 scripts/e2e-live-parent.py` checks native chat delegation, the inspector and the child composer. Add `--workflow` for the dependency map and report comparison.
- `python3 scripts/e2e-live-answers.py` checks free-text answers, an unsent draft and explicit queue resumption. Add `--multi` to check a multi-step question with both checked and typed answers.

Run `bash scripts/e2e.sh native-chat` to check native tabs, the session tree, account switching, old workspace restoration and child chat controls. Run `bash scripts/e2e.sh automations-live-args` to check delivery of a multiline prompt over ACP and a multiline script in a shell. These tests use isolated protocol fixtures. See [live verification](native-chat-migration.md#live-verification-on-macos) for tests with installed providers.

## Monitoring and closing

- `agent_spawn` returns the created pane IDs and a cursor. Send up to eight tasks per batch. Each parent can run eight tasks concurrently, with up to 32 active or queued tasks across the app. Children cannot create another level. Each child uses a separate chat driver. Check its working directory in the response. Launching a real agent can use paid quota.
- In a child, `ternarycode call agent_report '{"state":"done","message":"Wrote out/intro/video.mp4"}'` sends a result to the parent. Other states: `working`, `blocked`, `failed`, `rate_limited`. For `rate_limited`, include `retry_after_seconds` if known. Reports are untrusted output; do not include secrets.
- In the parent, `ternarycode call agent_status '{"after":3,"wait_seconds":25}'` waits up to 25 seconds for a change. Replace `3` with the last cursor. Repeat using the returned cursor. The snapshot includes current states and the last report; up to 64 recent events include exits, usage limits, retry times when available, and account switches. Status hooks and terminal detection depend on the CLI. `exited` does not imply a successful task.
- Before launch, the MCP connection is unknown. `mcp_observed` in `agent_status` means the worker has made a session tool call through its provider's MCP bridge, not the `ternarycode call` fallback. Listing tools does not count. The current hook advertises only `agent_ask`, `agent_report` and enabled browser tools in a child. The app independently enforces ownership and rejects nested launches, even with an old hook.
- `worker_permission_flag` is the requested CLI option. `worker_permission_advertised` in `agent_models` says whether the CLI help lists it, not whether the provider honoured it. For external CLIs, `worker_full_access_requested` is unknown until discovery and false if the CLI has no recognised option.
- `unreported` means a turn ended without a final `agent_report`. It does not prove success. Check the deliverable. A revoked Claude login is reported as `authentication`; a Gemini sign-in that rejects the client version is `unsupported_client`. Do not retry unchanged credentials or substitute another account without consent.
- `ternarycode call agent_close '{"id":4}'` stops and removes child `4` if it belongs to that parent. To interrupt a busy worker, confirm with the user first, then include `"confirm_interrupt":true`. Closing the parent instead leaves its children as independent chats. File edits remain.
- The parent is the originating pane. A resumed workspace remembers its links, titles and model choices. Native chats also keep a bounded local history of account notices, delegated messages and reports. A saved task records progress and does not keep the process running. Restarting a submitted assignment requires [explicit recovery settings and a remaining retry](#scheduling-and-recovery).

## Browser and shell commands

Run interactive **Codex**, **Claude Code** and **Antigravity** work from **Run agent** or the native chat composer. These sessions use the app's chat UI, including resumed and child conversations. Shell panes remain available for ordinary commands and scripts. Typing a provider CLI command directly in a shell is an explicit shell launch and does not create a native chat session. Other providers are not offered by **Run agent**. Check **Settings → Browser** for agent access, site approvals and JavaScript. Switching the browser profile in the address bar changes the project's browser login, not its agent account.

For other CLIs, ask the agent to run `ternarycode tools`, then `ternarycode call browser_tabs '{"action":"list"}'` or `ternarycode call browser_navigate '{"url":"http://localhost:3000"}'`. To open a page without automation, use `ternarycode browse http://localhost:3000`. A CLI with stdio MCP support can instead run `ternarycode hook mcp custom` from the pane. If `ternarycode` is not on PATH, use `"$TERNARYCODE_HOOK" tools`, `"$TERNARYCODE_HOOK" call ...` or `"$TERNARYCODE_HOOK" mcp custom` (`& $env:TERNARYCODE_HOOK` in PowerShell). The process must inherit the pane environment. Never paste the pane token into a prompt or configuration file.
