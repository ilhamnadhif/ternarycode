//! What Claude Code and Codex keep of a conversation, as text a phone can scroll back through:
//! both draw on the terminal's alternate screen, which keeps no scrollback, so the start of a
//! long answer is only in the agent's own file.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;
use tc_core::agent::AgentKind;

use crate::sessions::{Roots, claude_dir_name, names_desc, strip_verbatim, valid_session_id};

/// The file the agent keeps conversation `id` in (started in `cwd`, or elsewhere).
pub fn find(agent: AgentKind, roots: &Roots, cwd: &Path, id: &str) -> Option<PathBuf> {
    if !valid_session_id(id) {
        return None;
    }
    match agent {
        AgentKind::Claude => {
            let projects = roots.claude.join("projects");
            let name = format!("{id}.jsonl");
            let mut dirs = vec![projects.join(claude_dir_name(cwd))];
            if let Ok(real) = fs::canonicalize(cwd) {
                dirs.push(projects.join(claude_dir_name(&strip_verbatim(&real))));
            }
            if let Some(p) = dirs.iter().map(|d| d.join(&name)).find(|p| p.is_file()) {
                return Some(p);
            }
            // Started in another folder (the shell moved since).
            fs::read_dir(&projects).ok()?.flatten().map(|e| e.path().join(&name)).find(|p| p.is_file())
        }
        AgentKind::Codex => {
            let suffix = format!("{id}.jsonl");
            let mut days = 0;
            for year in names_desc(&roots.codex.join("sessions")) {
                for month in names_desc(&year) {
                    for day in names_desc(&month) {
                        days += 1;
                        if days > 400 {
                            return None;
                        }
                        let hit = fs::read_dir(&day).into_iter().flatten().flatten().map(|e| e.path()).find(|p| {
                            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("rollout-") && n.ends_with(&suffix))
                        });
                        if hit.is_some() {
                            return hit;
                        }
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// The conversation the agent had in `cwd` that was written to last, if written since `since`
/// (for a pane whose conversation id no hook told).
pub fn latest_since(agent: AgentKind, roots: &Roots, cwd: &Path, since: SystemTime) -> Option<PathBuf> {
    let s = crate::sessions::list(agent, cwd, roots, 1).into_iter().next().filter(|s| s.updated >= since)?;
    find(agent, roots, cwd, &s.id)
}

/// The conversation in `path` as lines of text, oldest first, and whether its start was left
/// out (at most the last `budget` bytes of the file are read).
pub fn render(agent: AgentKind, path: &Path, budget: u64) -> (Vec<String>, bool) {
    let (records, cut) = tail_records(path, budget);
    let mut out = Vec::new();
    match agent {
        AgentKind::Claude => claude(&records, &mut out),
        AgentKind::Codex => codex(&records, &mut out),
        _ => {}
    }
    (out, cut)
}

fn tail_records(path: &Path, budget: u64) -> (Vec<String>, bool) {
    let Ok(mut f) = File::open(path) else {
        return (Vec::new(), false);
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let from = len.saturating_sub(budget);
    let mut bytes = Vec::new();
    if f.seek(SeekFrom::Start(from)).is_err() || (&mut f).take(budget).read_to_end(&mut bytes).is_err() {
        return (Vec::new(), false);
    }
    if from > 0 {
        // The first line is cut.
        match bytes.iter().position(|b| *b == b'\n') {
            Some(i) => bytes.drain(..=i),
            None => bytes.drain(..),
        };
    }
    let text = String::from_utf8_lossy(&bytes);
    (text.split('\n').filter(|l| !l.trim().is_empty()).map(str::to_string).collect(), from > 0)
}

/// One entry: its first line after `marker`, the others under it.
fn entry(out: &mut Vec<String>, marker: &str, text: &str) {
    let text = text.trim_matches('\n');
    if text.trim().is_empty() {
        return;
    }
    if !out.is_empty() {
        out.push(String::new());
    }
    for (i, l) in text.lines().enumerate() {
        out.push(if i == 0 { format!("{marker}{}", l.trim_end()) } else { format!("  {}", l.trim_end()) });
    }
}

/// A command's or a tool's output under it: its first lines.
fn output(out: &mut Vec<String>, marker: &str, text: &str) {
    const SHOWN: usize = 3;
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    for (i, l) in lines.iter().take(SHOWN).enumerate() {
        out.push(format!("{}{}", if i == 0 { marker } else { "     " }, short(l, 160)));
    }
    if lines.len() > SHOWN {
        out.push(format!("     … +{} lines", lines.len() - SHOWN));
    }
}

fn short(s: &str, max: usize) -> String {
    let s = s.trim_end();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max).collect();
    t.push('…');
    t
}

/// The text of a content value: a string, or the `text` of its blocks.
fn content_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// The text between `<tag>` and `</tag>`.
fn tagged<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let start = s.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = s[start..].find(&format!("</{tag}>"))? + start;
    Some(s[start..end].trim())
}

// ----- Claude Code ------------------------------------------------------------------------

fn claude(records: &[String], out: &mut Vec<String>) {
    for line in records {
        // Most lines are not messages (and some are very long): only these are parsed.
        if !line.contains("\"type\":\"user\"") && !line.contains("\"type\":\"assistant\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let kind = v["type"].as_str().unwrap_or("");
        if !matches!(kind, "user" | "assistant") || v["isSidechain"].as_bool() == Some(true) || v["isMeta"].as_bool() == Some(true) {
            continue;
        }
        let content = &v["message"]["content"];
        if kind == "user" {
            if let Some(s) = content.as_str() {
                claude_typed(out, s);
            }
            for b in content.as_array().into_iter().flatten() {
                match b["type"].as_str() {
                    Some("text") => claude_typed(out, b["text"].as_str().unwrap_or("")),
                    Some("tool_result") => output(out, "  ⎿  ", &content_text(&b["content"])),
                    _ => {}
                }
            }
            continue;
        }
        for b in content.as_array().into_iter().flatten() {
            match b["type"].as_str() {
                Some("text") => entry(out, "⏺ ", b["text"].as_str().unwrap_or("")),
                Some("tool_use") => {
                    let name = b["name"].as_str().unwrap_or("Tool");
                    entry(out, "⏺ ", &format!("{name}({})", tool_summary(&b["input"])));
                }
                _ => {}
            }
        }
    }
}

/// What the user typed: a prompt, a slash command, or a `!` shell command.
fn claude_typed(out: &mut Vec<String>, s: &str) {
    let s = s.trim();
    if let Some(name) = tagged(s, "command-name") {
        let args = tagged(s, "command-args").unwrap_or("");
        entry(out, "> ", format!("{name} {args}").trim());
    } else if let Some(cmd) = tagged(s, "bash-input") {
        entry(out, "! ", cmd);
    } else if let Some(stdout) = tagged(s, "bash-stdout") {
        output(out, "  ⎿  ", stdout);
    } else if !s.starts_with('<') {
        entry(out, "> ", s);
    }
}

/// The part of a tool's input that says what it did (a command, a file, a pattern).
fn tool_summary(input: &Value) -> String {
    for key in ["command", "file_path", "path", "pattern", "url", "query", "description", "prompt", "skill"] {
        if let Some(s) = input[key].as_str() {
            return short(s.lines().next().unwrap_or(""), 100);
        }
    }
    String::new()
}

// ----- Codex ------------------------------------------------------------------------------

fn codex(records: &[String], out: &mut Vec<String>) {
    // Codex writes each finished item (`item_completed`); older ones only the model's messages.
    let items = records.iter().any(|l| l.contains("\"item_completed\""));
    for line in records {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let p = &v["payload"];
        if items {
            if v["type"] != "event_msg" || p["type"] != "item_completed" {
                continue;
            }
            let it = &p["item"];
            match it["type"].as_str() {
                Some("UserMessage") => {
                    let t = content_text(&it["content"]);
                    if !t.trim_start().starts_with('<') {
                        entry(out, "› ", &t);
                    }
                }
                Some("AgentMessage") => entry(out, "• ", &content_text(&it["content"])),
                Some("CommandExecution") => {
                    entry(out, "• Ran ", &codex_command(it));
                    output(out, "  └ ", it["aggregated_output"].as_str().unwrap_or(""));
                }
                Some("McpToolCall") => {
                    let (server, tool) = (it["server"].as_str().unwrap_or(""), it["tool"].as_str().unwrap_or(""));
                    entry(out, "• Called ", &format!("{server}.{tool}"));
                }
                _ => {}
            }
        } else {
            if v["type"] != "response_item" {
                continue;
            }
            match p["type"].as_str() {
                Some("message") => {
                    let t = content_text(&p["content"]);
                    match p["role"].as_str() {
                        Some("user") if !t.trim_start().starts_with('<') => entry(out, "› ", &t),
                        Some("assistant") => entry(out, "• ", &t),
                        _ => {}
                    }
                }
                Some("function_call" | "custom_tool_call" | "local_shell_call") => {
                    entry(out, "• ", p["name"].as_str().unwrap_or("Ran a tool"));
                }
                _ => {}
            }
        }
    }
}

/// The command line Codex ran (`zsh -lc "…"` shown as what is between the quotes).
fn codex_command(it: &Value) -> String {
    if let Some(cmd) = it["parsed_cmd"][0]["cmd"].as_str() {
        return short(cmd, 200);
    }
    let parts: Vec<&str> = it["command"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    match parts.as_slice() {
        [_, flag, script] if flag.starts_with('-') && flag.contains('c') => short(script, 200),
        _ => short(&parts.join(" "), 200),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, lines: &[Value]) -> PathBuf {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let text: String = lines.iter().map(|v| format!("{v}\n")).collect();
        fs::write(&p, text).unwrap();
        p
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tc-transcript-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn claude_conversation_as_text() {
        let home = tmp("claude");
        let roots = Roots::under(&home);
        let cwd = Path::new("/work/app");
        let id = "0b5a3e4c-1111-4222-8333-444455556666";
        let path = write(
            &home,
            &format!(".claude/projects/{}/{id}.jsonl", claude_dir_name(cwd)),
            &[
                serde_json::json!({"type":"permission-mode","permissionMode":"default"}),
                serde_json::json!({"type":"user","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>x</local-command-caveat>"}}),
                serde_json::json!({"type":"user","message":{"role":"user","content":"<command-name>/model</command-name>\n<command-args>opus</command-args>"}}),
                serde_json::json!({"type":"user","message":{"role":"user","content":"List the numbers\nfrom 1 to 3"}}),
                serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hmm"}]}}),
                serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","name":"Bash","input":{"command":"seq 1 3","description":"count"}}]}}),
                serde_json::json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"1\n2\n3\n4\n5"}]}}),
                serde_json::json!({"type":"assistant","isSidechain":true,"message":{"role":"assistant","content":[{"type":"text","text":"a subagent"}]}}),
                serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"1\n2\n3"}]}}),
            ],
        );
        assert_eq!(find(AgentKind::Claude, &roots, cwd, id), Some(path.clone()));
        // Started elsewhere: still found.
        assert_eq!(find(AgentKind::Claude, &roots, Path::new("/other"), id), Some(path.clone()));
        assert_eq!(find(AgentKind::Claude, &roots, cwd, "../x"), None);
        let (lines, cut) = render(AgentKind::Claude, &path, 1 << 20);
        assert!(!cut);
        assert_eq!(
            lines,
            [
                "> /model opus",
                "",
                "> List the numbers",
                "  from 1 to 3",
                "",
                "⏺ Bash(seq 1 3)",
                "  ⎿  1",
                "     2",
                "     3",
                "     … +2 lines",
                "",
                "⏺ 1",
                "  2",
                "  3",
            ]
        );
        // Only the end of a long file is read; its first (cut) line is left out.
        let (tail, cut) = render(AgentKind::Claude, &path, 120);
        assert!(cut);
        assert_eq!(tail.last().map(String::as_str), Some("  3"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn codex_conversation_as_text() {
        let home = tmp("codex");
        let roots = Roots::under(&home);
        let id = "01a2262d-d376-71c3-a81d-89f814f1d1cd";
        let item = |it: Value| serde_json::json!({"type":"event_msg","payload":{"type":"item_completed","item":it}});
        let path = write(
            &home,
            &format!(".codex/sessions/2026/11/29/rollout-2026-11-29T14-21-07-{id}.jsonl"),
            &[
                serde_json::json!({"type":"session_meta","payload":{"id":id,"cwd":"/work/app"}}),
                serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>x</environment_context>"}]}}),
                item(serde_json::json!({"type":"UserMessage","content":[{"type":"text","text":"count to 3"}]})),
                item(serde_json::json!({"type":"Reasoning","summary_text":[]})),
                item(serde_json::json!({"type":"CommandExecution","command":["/bin/zsh","-lc","seq 1 3"],"aggregated_output":"1\n2\n3\n","exit_code":0})),
                item(serde_json::json!({"type":"McpToolCall","server":"ternarycode","tool":"browser_navigate"})),
                item(serde_json::json!({"type":"AgentMessage","content":[{"type":"Text","text":"Done:\n1 2 3"}]})),
            ],
        );
        assert_eq!(find(AgentKind::Codex, &roots, Path::new("/anywhere"), id), Some(path.clone()));
        assert_eq!(find(AgentKind::Codex, &roots, Path::new("/anywhere"), "01a2262d-0000-0000-0000-000000000000"), None);
        let (lines, _) = render(AgentKind::Codex, &path, 1 << 20);
        assert_eq!(
            lines,
            [
                "› count to 3",
                "",
                "• Ran seq 1 3",
                "  └ 1",
                "     2",
                "     3",
                "",
                "• Called ternarycode.browser_navigate",
                "",
                "• Done:",
                "  1 2 3",
            ]
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn codex_without_items_reads_the_messages() {
        let home = tmp("codex-old");
        let path = write(
            &home,
            "r.jsonl",
            &[
                serde_json::json!({"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"rules"}]}}),
                serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]}}),
                serde_json::json!({"type":"response_item","payload":{"type":"function_call","name":"shell"}}),
                serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"hello"}]}}),
            ],
        );
        let (lines, _) = render(AgentKind::Codex, &path, 1 << 20);
        assert_eq!(lines, ["› hi", "", "• shell", "", "• hello"]);
        let _ = fs::remove_dir_all(&home);
    }
}
