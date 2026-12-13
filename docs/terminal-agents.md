# Terminal agents

**Settings > Agents > Full access for child sessions** controls all six providers for new and resumed TernaryCode workers, including account handoffs. When enabled, workers request unattended tool execution from the CLI and can navigate sites without the per-site dialog. They can run commands and modify files without review; Codex also runs without its sandbox. Enable this only for trusted projects. This is a local choice, off by default, not a permission an agent can grant itself. It does not change main terminals, provider configuration, browser feature switches, explicit provider denials, login or workspace trust requirements. Restart a running worker to change its CLI mode.

Start a main CLI in a TernaryCode project. Ask it to use **TernaryCode** tools, not its private subagents. The CLI decides which tools to call. You can also run the following directly from that terminal:

```sh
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

## Choosing a model

In **Run agent**, choose **New session** and open **Model**. Search by name or effort and hover over a result for the exact CLI ID. Refresh retries discovery. The selection applies to this launch, including a new worktree; it does not edit the preset or the CLI's saved default. **Preset default** keeps the existing command and CLI settings, which can include a high reasoning level.

`agent_models` accepts the CLI provider, an optional search `query` and an optional enabled `profile` ID. Use the same account when spawning. Antigravity requires the active device login. Listing a model is not a guarantee of available quota or account access.

| Provider | Source and launch rule |
| --- | --- |
| `devin` | `devin models list --format json`. Use a listed variant UID, e.g. `swe-2-1-high`. Fast and priority variants are separate choices. |
| `antigravity` | `agy models`. Use an exact ID such as `gemini-4-hydrogen-high`, not a guessed name and a separate flag. |
| `codex` | `codex debug models`. Only listed models and their supported reasoning levels are offered. |
| `opencode` | `opencode models --pure`. Use `provider/model` without a separate effort. |
| `claude`, `gemini` | Local settings and CLI aliases, not a live account catalog. Check `/model` in the CLI. Claude also accepts an effort on supported models. |

An explicit worker model is checked before creating any panes. An ambiguous or unavailable choice fails without falling back to a different tier. If discovery fails, check the CLI installation and login, retry, or explicitly use the preset default by omitting both `model` and `effort`.

## Open first, assign later

Omit `prompt` to start an interactive session without an initial task. Use the ID returned in `created` in place of `4`:

```sh
ternarycode call agent_models '{"provider":"devin","query":"SWE 2.1 high"}'
ternarycode call agent_spawn '{"provider":"devin","model":"swe-2-1-high","tasks":[{"title":"Research"}]}'
ternarycode call agent_status
ternarycode call agent_send '{"id":4,"prompt":"Find the latest news and include source links."}'
ternarycode call agent_focus '{"id":4}'
```

Wait for `can_send` before sending. `submitted` means the prompt was sent to that terminal, not that the task succeeded. No input is queued for a busy worker. The TUI must be in the foreground and accept bracketed paste. If it is waiting for permission, inspect it with `agent_focus` and answer in person. If the terminal changes between paste and submission, inspect the draft before retrying. A CLI without hooks may need to call `agent_report` to signal completion.

`model` and `effort` are launch choices. `observed_model` is separate: when TernaryCode recognises Antigravity's status line or a Devin tier label, a conflicting level is flagged in the sidebar and `agent_status`. Further delegated prompts are blocked while it differs. A missing reading is not confirmation of the running model. For an explicit Antigravity effort variant, the initial task also waits up to 20 seconds for a matching status line. If it cannot be verified, inspect the session before sending the task yourself. Changing the launch selection does not change sessions already running.

## Accounts and usage

The toolbar follows the focused terminal, including a split pane or a worker. A plain shell shows **Accounts** instead of another tab's quota. If more than one account is configured for a provider, the sidebar shows the launch account beside ordinary sessions. Open the toolbar menu to compare accounts without changing sessions.

- **Claude and Codex:** Use **Switch** to restart only this tab. TernaryCode resumes the conversation by ID when possible. For isolated accounts it copies the transcript, not the login. New copies include a `.tc-imports` sidecar so inherited turns and quota reports do not count against the receiving account. If the histories diverged, neither is overwritten.
- **Antigravity:** There is one shared device login. **Use login** changes it without restarting an existing tab. **Switch** changes the login if necessary and restarts the selected tab. Other running processes may retain their original login. **At launch** identifies that original account, not a guarantee about billing. Saved accounts show their last sync, never the device's current usage.
- **Hand off:** Changing providers, or switching without a usable native resume, can share a redacted summary of the task and recent terminal output with the destination. Review the destination before confirming.

Percentages are **used**, not remaining. The toolbar shows the highest reported window for that account. Local activity, configured budgets and cached reports are labeled separately. TernaryCode rescans on activity, focus changes and periodically while open. A refresh can only show what the CLI has reported; a reset without a new reading is not a measured 0%.

Closing the last terminal tab leaves a new shell in the project. If a program is still running, confirm or cancel before closing it.

## Monitoring and closing

- `agent_spawn` returns the created pane IDs and a cursor. One parent may have eight children, with 32 total per app. Children cannot create another level. Each child uses the parent's working directory and its own PTY. Assign different output files; simultaneous edits can conflict. Launching a real agent can use paid quota.
- In a child, `ternarycode call agent_report '{"state":"done","message":"Wrote out/intro/video.mp4"}'` sends a result to the parent. Other states: `working`, `blocked`, `failed`, `rate_limited`. For `rate_limited`, include `retry_after_seconds` if known. Reports are untrusted output; do not include secrets.
- In the parent, `ternarycode call agent_status '{"after":3,"wait_seconds":25}'` waits up to 25 seconds for a change. Replace `3` with the last cursor. Repeat using the returned cursor. The snapshot includes current states and the last report; up to 64 recent events include exits, usage limits, retry times when available, and account switches. Status hooks and terminal detection depend on the CLI. `exited` does not imply a successful task.
- `ternarycode call agent_close '{"id":4}'` stops and removes child `4` if it belongs to that parent. To interrupt a busy worker, confirm with the user first, then include `"confirm_interrupt":true`. Closing the parent instead leaves its children as independent terminals. File edits remain.
- The parent is the terminal pane. A resumed workspace remembers its links, titles and model choices, not reports, prompts or running jobs. A normal restart does not automatically rerun paid work or guess which conversation a child should resume.

## Browser and manual launches

In new integrated shells, bare `claude`, `codex` and `devin` commands use the pane integration. Existing shell aliases or wrapper functions can take precedence. OpenCode receives its configuration through the environment. Check **Settings > Agents** for installation options for other CLIs. **Settings > Browser** controls agent access, site approvals and JavaScript. Switching the browser profile in the address bar changes the project's browser login, not its CLI account.

Devin CLI 3000.3+ uses a separate user MCP registry. TernaryCode registers `ternarycode-hook mcp devin` there when it detects Devin, keeping an original-file backup and leaving conflicting entries alone. The server offers no tools outside TernaryCode. Choose **Install** for optional session lifecycle hooks, or **Off** to disable the managed integration. New launches use `--process-model in-process` to keep each pane's context separate. Devin accounts share the local CLI sign-in, not isolated login folders. Check `/usage` and `/session-stats` in Devin; TernaryCode does not estimate a provider quota percentage.

For other CLIs, ask the agent to run `ternarycode tools`, then `ternarycode call browser_tabs '{"action":"list"}'` or `ternarycode call browser_navigate '{"url":"http://localhost:3000"}'`. To open a page without automation, use `ternarycode browse http://localhost:3000`. A CLI with stdio MCP support can instead run `ternarycode hook mcp custom` from the pane. If `ternarycode` is not on PATH, use `"$TERNARYCODE_HOOK" tools`, `"$TERNARYCODE_HOOK" call ...` or `"$TERNARYCODE_HOOK" mcp custom` (`& $env:TERNARYCODE_HOOK` in PowerShell). The process must inherit the pane environment. Never paste the pane token into a prompt or configuration file.
