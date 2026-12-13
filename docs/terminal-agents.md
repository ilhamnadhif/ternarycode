# Terminal agents

Start a main CLI in a TernaryCode project. Ask it to use **TernaryCode** tools, not its private subagents. The CLI decides which tools to call. You can also run the following directly from that terminal:

```sh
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

Use an installed provider: `claude`, `codex`, `devin`, `opencode`, `antigravity` or `gemini`. The provider is a CLI, not a model family. `model` is an optional CLI model ID or alias; `effort` is supported separately by Claude Code, Codex and Antigravity. Use a supported combination for your account. For example, use `{"provider":"devin","model":"sonnet","tasks":[{"title":"Review","prompt":"Review the staged changes."}]}` to run Sonnet via Devin CLI. To choose an account, pass its enabled TernaryCode `profile` ID. Antigravity requires the active login.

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
- `ternarycode call agent_close '{"id":4}'` stops and removes child `4` if it belongs to that parent. Closing the parent instead leaves its children as independent terminals. File edits remain.
- The parent is the terminal pane. A resumed workspace remembers its links, titles and model choices, not reports, prompts or running jobs. A normal restart does not automatically rerun paid work or guess which conversation a child should resume.

## Browser and manual launches

In new integrated shells, bare `claude`, `codex` and `devin` commands use the pane integration. Existing shell aliases or wrapper functions can take precedence. OpenCode receives its configuration through the environment. Check **Settings > Agents** for installation options for other CLIs. **Settings > Browser** controls agent access, site approvals and JavaScript. Switching the browser profile in the address bar changes the project's browser login, not its CLI account.

Devin CLI 3000.3+ uses a separate user MCP registry. TernaryCode registers `ternarycode-hook mcp devin` there when it detects Devin, keeping an original-file backup and leaving conflicting entries alone. The server offers no tools outside TernaryCode. Choose **Install** for optional session lifecycle hooks, or **Off** to disable the managed integration. New launches use `--process-model in-process` to keep each pane's context separate. Devin accounts share the local CLI sign-in, not isolated login folders. Check `/usage` and `/session-stats` in Devin; TernaryCode does not estimate a provider quota percentage.

For other CLIs, ask the agent to run `ternarycode tools`, then `ternarycode call browser_tabs '{"action":"list"}'` or `ternarycode call browser_navigate '{"url":"http://localhost:3000"}'`. To open a page without automation, use `ternarycode browse http://localhost:3000`. A CLI with stdio MCP support can instead run `ternarycode hook mcp custom` from the pane. If `ternarycode` is not on PATH, use `"$TERNARYCODE_HOOK" tools`, `"$TERNARYCODE_HOOK" call ...` or `"$TERNARYCODE_HOOK" mcp custom` (`& $env:TERNARYCODE_HOOK` in PowerShell). The process must inherit the pane environment. Never paste the pane token into a prompt or configuration file.
