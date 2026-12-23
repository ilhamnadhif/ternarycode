//! Pure autocomplete, fuzzy file/skill ranking, and clickable Markdown link resolution
//! for Hybrid Agent Chat Mode (`@` files, `/` commands & skills, `$` Codex skills).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::chat::ChatSession;

/// Active inline trigger token at the end of the composer input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposerTrigger {
    File {
        start: usize,
        raw_token: String,
        query: String,
    },
    Command {
        start: usize,
        raw_token: String,
        query: String,
        prefix: char,
    },
}

impl ComposerTrigger {
    pub fn start(&self) -> usize {
        match self {
            Self::File { start, .. } | Self::Command { start, .. } => *start,
        }
    }

    pub fn raw_token(&self) -> &str {
        match self {
            Self::File { raw_token, .. } | Self::Command { raw_token, .. } => raw_token,
        }
    }
}

/// Detects an active `@file`, `/command`, or `$skill` token at the end of `text`.
/// Only triggers when the marker begins the text or follows whitespace (so `a@b.com` or `src/main.rs`
/// never trigger spurious popovers).
pub fn detect_composer_trigger(text: &str, supports_dollar_skills: bool) -> Option<ComposerTrigger> {
    if text.is_empty() || text.ends_with(char::is_whitespace) {
        return None;
    }
    let start = text
        .rfind(char::is_whitespace)
        .map(|idx| idx + text[idx..].chars().next().map_or(1, char::len_utf8))
        .unwrap_or(0);
    let token = &text[start..];
    let first = token.chars().next()?;
    let rest = &token[first.len_utf8()..];
    match first {
        '@' => {
            // Strip an accidental leading `/` (e.g. `@/` or `@/src`) so file search stays forgiving.
            let query = rest.trim_start_matches('/').to_string();
            Some(ComposerTrigger::File {
                start,
                raw_token: token.to_string(),
                query,
            })
        }
        '/' => Some(ComposerTrigger::Command {
            start,
            raw_token: token.to_string(),
            query: rest.to_string(),
            prefix: '/',
        }),
        '$' if supports_dollar_skills => Some(ComposerTrigger::Command {
            start,
            raw_token: token.to_string(),
            query: rest.to_string(),
            prefix: '$',
        }),
        _ => None,
    }
}

/// One scored workspace file candidate for the `@` mention picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileCandidate {
    /// Forward-slash relative path inserted after `@` (e.g. `src/ui/chat_ui.rs`).
    pub rel_path: String,
    pub file_name: String,
    pub parent_dir: String,
    pub is_open_tab: bool,
}

/// Filters and ranks workspace files for `@query`, prioritizing open editor tabs when empty.
pub fn build_file_candidates(
    files: &[PathBuf],
    open_files: &[PathBuf],
    query: &str,
    limit: usize,
) -> Vec<FileCandidate> {
    let q = query.trim().to_ascii_lowercase();
    let open_set: HashSet<String> = open_files
        .iter()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();

    let mut scored: Vec<(i32, FileCandidate)> = Vec::new();
    for path in files {
        let rel = path.to_string_lossy().replace('\\', "/");
        if rel.is_empty() {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&rel)
            .to_string();
        let parent_dir = path
            .parent()
            .and_then(|p| p.to_str())
            .map(|s| s.replace('\\', "/"))
            .filter(|s| !s.is_empty() && s != ".")
            .unwrap_or_default();
        let is_open_tab = open_set.contains(&rel);

        let score = if q.is_empty() {
            let depth = rel.matches('/').count() as i32;
            (if is_open_tab { 1000 } else { 0 }) - depth * 4
        } else {
            let fname_low = file_name.to_ascii_lowercase();
            let rel_low = rel.to_ascii_lowercase();
            let base = if fname_low == q {
                500
            } else if fname_low.starts_with(&q) {
                380 - (fname_low.len() as i32).min(80)
            } else if let Some(pos) = fname_low.find(&q) {
                260 - pos as i32 * 3 - (fname_low.len() as i32).min(60)
            } else if let Some(pos) = rel_low.find(&q) {
                180 - pos as i32
            } else if let Some(s) = fuzzy_subseq_score(&q, &fname_low) {
                120 + s
            } else if let Some(s) = fuzzy_subseq_score(&q, &rel_low) {
                40 + s
            } else {
                continue;
            };
            base + if is_open_tab { 25 } else { 0 }
        };

        scored.push((
            score,
            FileCandidate {
                rel_path: rel,
                file_name,
                parent_dir,
                is_open_tab,
            },
        ));
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.rel_path.cmp(&b.1.rel_path)));
    scored.into_iter().take(limit).map(|(_, c)| c).collect()
}

/// One unified slash-command or skill candidate shown in the `/` or `$` popover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandCandidate {
    pub name: String,
    pub trigger_prefix: char,
    pub description: String,
    pub argument_hint: Option<String>,
    pub badge: &'static str,
    /// When true (and typed at start of composer), selecting runs the built-in action immediately.
    pub execute_immediately: bool,
}

/// Builds the merged catalog of TernaryCode built-in commands + live SDK commands & skills
/// discovered from the active agent (`agy`, `claude`, `codex`, `opencode`, `gemini`).
pub fn build_command_candidates(
    chat: &ChatSession,
    prefix: char,
    query: &str,
    at_start: bool,
) -> Vec<CommandCandidate> {
    let mut all: Vec<CommandCandidate> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // 1. Built-in TernaryCode local commands (available when triggered with `/`).
    if prefix == '/' {
        let mut builtins: Vec<(&str, &str, bool)> = vec![
            ("plan", "Toggle read-only Plan mode on/off (Shift+Tab cycles modes)", true),
            ("usage", "Show live account quota & session context usage", true),
            ("status", "Inspect active agent, profile, model, effort, mode & tokens", true),
            ("review", "Review uncommitted workspace git diff with the agent", true),
            ("compact", "Compact conversation history to free context window", true),
            ("undo", "Open Turn Checkpoint restore to revert the last turn's edits", true),
            ("copy", "Copy the latest assistant response to clipboard", true),
            ("export", "Export this conversation as a Markdown file", true),
            ("new", "Start a fresh conversation in a new tab", true),
            ("clear", "Clear messages and start a fresh conversation", true),
            ("model", "Choose model for this agent", true),
        ];
        if chat.capabilities.supports_effort && !chat.efforts.is_empty() {
            builtins.push(("effort", "Change reasoning effort depth", true));
        }
        if chat.capabilities.supports_modes && !chat.modes.is_empty() {
            builtins.push(("mode", "Change execution & approval mode", true));
        }
        builtins.push(("help", "Show Chat shortcuts, built-in commands & live skills", true));

        for (name, desc, instant) in builtins {
            seen.insert(name.to_string());
            all.push(CommandCandidate {
                name: name.to_string(),
                trigger_prefix: '/',
                description: desc.to_string(),
                argument_hint: None,
                badge: "Built-in",
                execute_immediately: instant && at_start,
            });
        }
    }

    // 2. Live commands & skills advertised by the agent's native SDK/protocol.
    for cmd in &chat.commands {
        if prefix == '$' && cmd.trigger_prefix != '$' && !cmd.is_skill {
            continue;
        }
        let key = cmd.name.to_ascii_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.insert(key);
        all.push(CommandCandidate {
            name: cmd.name.clone(),
            trigger_prefix: cmd.trigger_prefix,
            description: cmd.description.clone(),
            argument_hint: cmd.argument_hint.clone(),
            badge: if cmd.is_skill { "Skill" } else { "Command" },
            execute_immediately: false,
        });
    }

    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return all;
    }

    let mut scored: Vec<(i32, usize, CommandCandidate)> = Vec::new();
    for (idx, item) in all.into_iter().enumerate() {
        let name_low = item.name.to_ascii_lowercase();
        let desc_low = item.description.to_ascii_lowercase();
        let score = if name_low == q {
            500
        } else if name_low.starts_with(&q) {
            360 - (name_low.len() as i32).min(60)
        } else if let Some(pos) = name_low.find(&q) {
            240 - pos as i32 * 3
        } else if let Some(s) = fuzzy_subseq_score(&q, &name_low) {
            130 + s
        } else if desc_low.contains(&q) {
            60
        } else {
            continue;
        };
        scored.push((score, idx, item));
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, c)| c).collect()
}

fn fuzzy_subseq_score(query: &str, haystack: &str) -> Option<i32> {
    let mut score = 0i32;
    let mut last_idx: Option<usize> = None;
    let mut chars = haystack.char_indices().peekable();
    for qc in query.chars() {
        let mut found = None;
        for (idx, hc) in chars.by_ref() {
            if hc == qc {
                found = Some(idx);
                break;
            }
        }
        let pos = found?;
        if let Some(prev) = last_idx {
            if pos == prev + 1 {
                score += 12; // consecutive match bonus
            } else {
                score -= ((pos - prev) as i32).min(10);
            }
        } else if pos == 0 {
            score += 16;
        }
        last_idx = Some(pos);
    }
    Some(score)
}

/// Destination resolved from clicking a Markdown link `[label](url)` inside an Assistant message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedLink {
    OpenFile { path: PathBuf, line: Option<usize> },
    OpenUrl(String),
}

/// Resolves a Markdown link URL into an editor file open (`file://`, absolute, or workspace-relative)
/// or a page in the project's Browser panel.
pub fn resolve_markdown_link(url: &str, cwd: &Path) -> Option<ResolvedLink> {
    let raw = url.trim();
    if raw.is_empty() {
        return None;
    }
    if crate::platform::web_url(raw) {
        return Some(ResolvedLink::OpenUrl(raw.to_string()));
    }
    let (is_file_url, stripped) = if let Some(rest) = raw.strip_prefix("file://localhost") {
        (true, rest)
    } else if let Some(rest) = raw.strip_prefix("file://") {
        (true, rest)
    } else {
        (false, raw)
    };
    let (path_part, line) = split_path_and_line(stripped);
    let mut decoded = percent_decode(path_part);
    // RFC 8089 Windows `file:///C:/...` URIs carry a leading `/` before the drive letter;
    // strip it so `PathBuf` resolves cleanly as `C:/...` on Windows (and cross-platform tests).
    if is_file_url
        && let Some(after_slash) = decoded.strip_prefix('/')
        && is_windows_drive_path(after_slash)
    {
        decoded = after_slash.to_string();
    }
    let candidate = PathBuf::from(&decoded);
    if candidate.is_absolute()
        || (is_file_url && (decoded.starts_with('/') || is_windows_drive_path(&decoded)))
    {
        return Some(ResolvedLink::OpenFile { path: candidate, line });
    }
    let joined = cwd.join(&candidate);
    if joined.exists() {
        return Some(ResolvedLink::OpenFile { path: joined, line });
    }
    None
}

fn is_windows_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
}

fn split_path_and_line(raw: &str) -> (&str, Option<usize>) {
    // Handle `#L123` or `#L123-L145`
    if let Some((p, frag)) = raw.split_once('#') {
        let line = frag
            .strip_prefix('L')
            .or_else(|| frag.strip_prefix('l'))
            .unwrap_or(frag)
            .split(['-', ':', ','])
            .next()
            .and_then(|n| n.parse::<usize>().ok());
        return (p, line);
    }
    // Handle trailing `:123` (avoiding Windows drive `C:\`)
    if let Some((p, tail)) = raw.rsplit_once(':')
        && !p.is_empty()
        && tail.chars().all(|c| c.is_ascii_digit())
        && let Ok(line) = tail.parse::<usize>()
    {
        return (p, Some(line));
    }
    (raw, None)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tc_core::agent::AgentKind;

    #[test]
    fn detects_at_slash_and_dollar_triggers_without_false_positives() {
        assert_eq!(
            detect_composer_trigger("@", false),
            Some(ComposerTrigger::File { start: 0, raw_token: "@".into(), query: "".into() })
        );
        assert_eq!(
            detect_composer_trigger("@/", false),
            Some(ComposerTrigger::File { start: 0, raw_token: "@/".into(), query: "".into() })
        );
        assert_eq!(
            detect_composer_trigger("tolong cek @chat_ui", false),
            Some(ComposerTrigger::File { start: 11, raw_token: "@chat_ui".into(), query: "chat_ui".into() })
        );
        assert_eq!(detect_composer_trigger("user@gmail.com", false), None);
        assert_eq!(detect_composer_trigger("src/main.rs", false), None);
        assert_eq!(
            detect_composer_trigger("/us", false),
            Some(ComposerTrigger::Command { start: 0, raw_token: "/us".into(), query: "us".into(), prefix: '/' })
        );
        assert_eq!(
            detect_composer_trigger("pakai $doc", true),
            Some(ComposerTrigger::Command { start: 6, raw_token: "$doc".into(), query: "doc".into(), prefix: '$' })
        );
        assert_eq!(detect_composer_trigger("@chat_ui ", false), None);
    }

    #[test]
    fn ranks_files_with_open_tab_and_basename_priority() {
        let files = vec![
            PathBuf::from("crates/tc-chat/src/model.rs"),
            PathBuf::from("src/ui/chat_ui.rs"),
            PathBuf::from("src/chat.rs"),
        ];
        let open = vec![PathBuf::from("src/ui/chat_ui.rs")];
        let empty_q = build_file_candidates(&files, &open, "", 10);
        assert_eq!(empty_q[0].rel_path, "src/ui/chat_ui.rs");
        assert!(empty_q[0].is_open_tab);

        let q = build_file_candidates(&files, &[], "chat_ui", 10);
        assert_eq!(q[0].rel_path, "src/ui/chat_ui.rs");
    }

    #[test]
    fn merges_builtin_and_sdk_commands_without_duplicates() {
        let mut chat = ChatSession::new(AgentKind::Antigravity, None, None);
        chat.commands = vec![
            tc_chat::SlashCommand {
                name: "compact".into(),
                description: "ACP compact".into(),
                argument_hint: None,
                is_skill: false,
                trigger_prefix: '/',
            },
            tc_chat::SlashCommand {
                name: "forma".into(),
                description: "3D CAD modeling skill".into(),
                argument_hint: None,
                is_skill: true,
                trigger_prefix: '/',
            },
        ];
        let all = build_command_candidates(&chat, '/', "", true);
        assert_eq!(all.iter().filter(|c| c.name == "compact").count(), 1);
        assert!(all.iter().any(|c| c.name == "usage" && c.execute_immediately));
        assert!(all.iter().any(|c| c.name == "forma" && c.badge == "Skill"));
        let skills = build_command_candidates(&chat, '$', "", true);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "forma");
        assert_eq!(skills[0].trigger_prefix, '/');
        let filtered = build_command_candidates(&chat, '/', "for", true);
        assert_eq!(filtered[0].name, "forma");
    }

    #[test]
    fn resolves_file_urls_with_line_ranges_and_http_urls() {
        let cwd = Path::new("/tmp");
        assert_eq!(
            resolve_markdown_link("file:///Users/me/app/src/main.rs#L42-L55", cwd),
            Some(ResolvedLink::OpenFile {
                path: PathBuf::from("/Users/me/app/src/main.rs"),
                line: Some(42),
            })
        );
        assert_eq!(
            resolve_markdown_link("file:///C:/Users/me/app/src/main.rs#L42-L55", cwd),
            Some(ResolvedLink::OpenFile {
                path: PathBuf::from("C:/Users/me/app/src/main.rs"),
                line: Some(42),
            })
        );
        assert_eq!(
            resolve_markdown_link("https://example.com/docs", cwd),
            Some(ResolvedLink::OpenUrl("https://example.com/docs".into()))
        );
    }
}
