//! What an agent's terminal is asking the user right now, read from its screen: a permission
//! (run a command, edit a file), a question with choices (Claude Code's AskUserQuestion,
//! Antigravity CLI's ask_question), a plan to approve, a folder to trust, an update, or any
//! other menu. The phone companion shows it as a card with buttons and answers through
//! [`answer_steps`], which turns a choice into keys (the cursor is moved step by step against
//! the screen, so the choice lands on the right line whatever the agent's own keys).
//!
//! Each agent draws its own: Claude Code marks the cursor with `❯`, Codex with `›`, Antigravity
//! CLI with `>`. The screens in `tests/agent_screens` are real ones (Claude Code 2.1, Codex
//! 0.172, Antigravity CLI 1.5) and the tests below read every one of them.

use serde::Serialize;
use tc_core::agent::AgentKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptKind {
    /// Run a command, edit a file, use a tool.
    Permission,
    /// A question with choices (one step of several, or a review of the answers).
    Question,
    /// A plan to approve before the agent starts editing.
    Plan,
    /// Trust the folder before the agent starts.
    Trust,
    /// Install a newer version of the agent.
    Update,
    /// Any other list to pick from (a model, a setting).
    Select,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionRole {
    /// Yes, once.
    Allow,
    /// Yes, and do not ask again (for the command, the folder, the session).
    AllowAlways,
    /// No (the agent then waits for what to do instead).
    Deny,
    /// An answer of one's own, typed in ("Type something.", "Write-in…").
    Text,
    /// Sends the answers given.
    Submit,
    /// Leaves the question to talk about it.
    Chat,
    Cancel,
    Neutral,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DetailKind {
    Command,
    Diff,
    Plan,
    Text,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PromptOption {
    /// Its place in the list as drawn (the cursor moves through them in this order).
    pub index: usize,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub role: OptionRole,
    /// The agent's own key for it (Codex: `y`, `p`, `a`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Ticked, in a list of several choices.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
}

/// Where a question of several stands (Claude Code's tabs, Antigravity CLI's `Question 1/2`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PromptStep {
    pub index: usize,
    pub total: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub answered: Vec<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentPrompt {
    /// The same while the same thing is asked (not the cursor, ticks or typed text).
    pub id: String,
    /// The same while a question of the same form is asked (title, choices, step), whatever
    /// its details: an answer given while the agent was still drawing them is still meant for
    /// it (but not for another command to approve).
    pub form_id: String,
    pub kind: PromptKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// A short heading: "Bash command", "Which color do you like?", "Trust this folder?".
    pub title: String,
    /// The line that asks, when it is not the title ("Do you want to proceed?").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// More lines around it (a reason, a description, the folder).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// The command, the change, or the plan the answer is about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail_kind: Option<DetailKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<PromptStep>,
    /// Several choices can be ticked.
    pub multi: bool,
    pub options: Vec<PromptOption>,
    /// The option under the cursor.
    pub selected: usize,
    /// A text field that is open for an answer (Antigravity CLI's write-in), with its text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    pub can_cancel: bool,
    /// The agent's own key hint line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// What the agent is doing, from its status lines.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct AgentActivity {
    pub working: bool,
    /// "Orbiting…", "Working", "Generating…".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// "2s · ↓ 74 tokens".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// "auto mode", "plan mode", "accept-edits".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// One parsed line of a list.
#[derive(Clone, Debug)]
struct Item {
    cursor: bool,
    label: String,
    /// Column where the label starts.
    col: usize,
    description: Vec<String>,
    pseudo: bool,
}

fn indent(s: &str) -> usize {
    s.chars().take_while(|c| *c == ' ').count()
}

/// A solid rule across the screen (`───`, `▔▔▔`); not the dashed one around a command.
fn is_rule(s: &str) -> bool {
    let t = s.trim();
    t.chars().count() >= 30 && t.chars().all(|c| matches!(c, '─' | '━' | '═' | '▔' | '▁' | '-' | '_' | '—'))
}

fn is_dash_rule(s: &str) -> bool {
    let t = s.trim();
    t.chars().count() >= 8 && t.chars().all(|c| c == '╌')
}

/// `[ ] x`, `[✔] x`, `[x] x` → (checked, rest).
fn checkbox(s: &str) -> Option<(bool, &str)> {
    for (mark, on) in [("[ ]", false), ("[✔]", true), ("[x]", true), ("[X]", true), ("[✓]", true), ("[*]", true)] {
        if let Some(rest) = s.strip_prefix(mark) {
            return Some((on, rest.trim_start()));
        }
    }
    None
}

/// A list line: optional cursor, optional `N.`, the label.
fn list_line(line: &str, cursor_chars: &[char]) -> Option<(bool, Option<usize>, String, usize)> {
    let lead = indent(line);
    let rest = &line[lead..];
    let mut chars = rest.chars();
    let first = chars.next()?;
    let (cursor, after) = if cursor_chars.contains(&first) && rest[first.len_utf8()..].starts_with(' ') {
        (true, rest[first.len_utf8()..].trim_start())
    } else {
        (false, rest)
    };
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    if !digits.is_empty() && digits.len() <= 2 {
        let tail = &after[digits.len()..];
        if let Some(label) = tail.strip_prefix(". ").or_else(|| tail.strip_prefix(") ")) {
            let label = label.trim_start();
            let col = line[..line.len() - label.len()].chars().count();
            return Some((cursor, digits.parse().ok(), label.trim().to_string(), col));
        }
    }
    if cursor && !after.trim().is_empty() {
        let col = line[..line.len() - after.len()].chars().count();
        return Some((true, None, after.trim().to_string(), col));
    }
    None
}

/// The numbered (or cursor-marked) list just above line `end`: the run of options and the lines
/// that belong to them (descriptions, wrapped labels, "Submit" and similar lines without a
/// number), from the top. `cols` tells a wrapped label from a description.
/// `wrapped`: a line under an option that is indented like its label continues the label (Codex
/// and Antigravity CLI wrap long labels so; Claude Code puts descriptions there and wraps at the
/// screen's edge).
fn list_above(lines: &[&str], end: usize, cursor_chars: &[char], cols: usize, window: usize, wrapped: bool) -> Option<(usize, Vec<Item>)> {
    let lo = end.saturating_sub(window);
    // The numbered options: the last run 1..n going up from `end`.
    let mut numbered: Vec<(usize, bool, usize, String, usize)> = Vec::new();
    for i in (lo..end).rev() {
        if let Some((cursor, Some(n), label, col)) = list_line(lines[i], cursor_chars) {
            if let Some(&(_, _, next, _, _)) = numbered.last()
                && n + 1 != next
            {
                if n + 1 > next {
                    break;
                }
                continue;
            }
            numbered.push((i, cursor, n, label, col));
            if n == 1 {
                break;
            }
        }
    }
    numbered.reverse();
    let mut items: Vec<Item> = Vec::new();
    let start;
    if numbered.first().is_some_and(|f| f.2 == 1) {
        start = numbered[0].0;
        let num_lines: Vec<usize> = numbered.iter().map(|n| n.0).collect();
        let mut next_num = 0;
        let mut i = start;
        while i < end {
            let line = lines[i];
            if next_num < numbered.len() && num_lines[next_num] == i {
                let (_, cursor, _, label, col) = numbered[next_num].clone();
                items.push(Item { cursor, label, col, description: Vec::new(), pseudo: false });
                next_num += 1;
            } else if line.trim().is_empty() || is_rule(line) {
                // A blank or a rule inside the list (Claude Code puts one before "Chat about this").
            } else if let Some(last) = items.last_mut() {
                let lead = indent(line);
                let text = line.trim();
                let cursor_here = line.trim_start().starts_with(cursor_chars);
                if (lead >= last.col && !cursor_here) || lead > last.col {
                    let prev_wrapped = last.description.is_empty() && (wrapped || lines[i - 1].chars().count() + 2 >= cols);
                    if prev_wrapped {
                        last.label = format!("{} {text}", last.label);
                    } else if is_pseudo_item(text) && lead <= last.col + 3 {
                        let cursor = false;
                        items.push(Item { cursor, label: text.to_string(), col: lead, description: Vec::new(), pseudo: true });
                    } else {
                        last.description.push(text.to_string());
                    }
                } else if let Some((cursor, None, label, col)) = list_line(line, cursor_chars) {
                    items.push(Item { cursor, label, col, description: Vec::new(), pseudo: true });
                } else if is_pseudo_item(text) {
                    items.push(Item { cursor: false, label: text.to_string(), col: lead, description: Vec::new(), pseudo: true });
                } else if let Some(sub) = text.strip_prefix('▸') {
                    // A line that opens more choices ("▸   More models").
                    items.push(Item { cursor: false, label: sub.trim().to_string(), col: lead, description: Vec::new(), pseudo: true });
                } else {
                    // A line of its own under the list (a hint): the list ended above it.
                    break;
                }
            }
            i += 1;
        }
    } else {
        // No numbers: lines that share the cursor line's column (Claude Code's and Antigravity
        // CLI's trust question, Antigravity CLI's model list).
        let cur = (lo..end).rev().find(|&i| list_line(lines[i], cursor_chars).is_some_and(|l| l.0 && l.1.is_none()))?;
        let (_, _, _, col) = list_line(lines[cur], cursor_chars)?;
        let fits = |i: usize| -> Option<(bool, String)> {
            let line = lines[i];
            if let Some((cursor, None, label, c)) = list_line(line, cursor_chars) {
                return (c == col).then_some((cursor, label));
            }
            let t = line.trim();
            (!t.is_empty() && !is_rule(line) && !is_dash_rule(line) && indent(line) == col).then(|| (false, t.to_string()))
        };
        let mut top = cur;
        while top > lo && fits(top - 1).is_some() {
            top -= 1;
        }
        let mut bottom = cur;
        while bottom + 1 < end && fits(bottom + 1).is_some() {
            bottom += 1;
        }
        if bottom == top {
            return None;
        }
        start = top;
        for i in top..=bottom {
            let (cursor, label) = fits(i)?;
            items.push(Item { cursor, label, col, description: Vec::new(), pseudo: false });
        }
    }
    (items.len() >= 2).then_some((start, items))
}

fn is_pseudo_item(t: &str) -> bool {
    matches!(t, "Submit" | "Submit answers" | "Next" | "Done")
}

fn role_of(label: &str, key: Option<&str>) -> OptionRole {
    let l = label.to_lowercase();
    let starts = |p: &str| l.starts_with(p);
    if key == Some("esc") {
        return OptionRole::Deny;
    }
    if starts("type something") || starts("write-in") || starts("tell claude what to change") || starts("other…") {
        return OptionRole::Text;
    }
    if starts("chat about this") {
        return OptionRole::Chat;
    }
    if l == "submit" || starts("submit answers") || starts("submit all") {
        return OptionRole::Submit;
    }
    if l == "cancel" {
        return OptionRole::Cancel;
    }
    if starts("no") && (l.len() == 2 || l[2..].starts_with([',', ' '])) || starts("deny") || starts("reject") || starts("don't trust") || starts("back to") {
        return OptionRole::Deny;
    }
    if starts("yes") || starts("trust") || starts("allow") || starts("approve") || starts("proceed") {
        let always = ["always", "don't ask again", "don’t ask again", "switch to", "allow all", "persist", "for this session", "for these files"];
        if l != "yes" && always.iter().any(|a| l.contains(a)) && !l.contains("trust") {
            return OptionRole::AllowAlways;
        }
        return OptionRole::Allow;
    }
    OptionRole::Neutral
}

/// `Yes, proceed (y)` → (`Yes, proceed`, `y`).
fn split_key(label: &str) -> (String, Option<String>) {
    if let Some(open) = label.rfind(" (")
        && label.ends_with(')')
    {
        let key = &label[open + 2..label.len() - 1];
        if !key.is_empty() && key.len() <= 5 && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return (label[..open].trim_end().to_string(), Some(key.to_ascii_lowercase()));
        }
    }
    (label.to_string(), None)
}

fn options_from(items: &[Item], codex_keys: bool) -> (Vec<PromptOption>, usize, bool) {
    let mut out = Vec::new();
    let mut selected = 0;
    let mut multi = false;
    for (i, it) in items.iter().enumerate() {
        let (label, key) = if codex_keys { split_key(&it.label) } else { (it.label.clone(), None) };
        let (checked, label) = match checkbox(&label) {
            Some((on, rest)) => {
                multi = true;
                (Some(on), rest.to_string())
            }
            None => (None, label),
        };
        let label = label.trim_end_matches(['.', '…']).trim().to_string();
        let label = if label.is_empty() { it.label.clone() } else { label };
        // A menu drawn in columns: "Sonnet 5.5             Most efficient for simpler tasks".
        let (label, column) = match label.find("  ") {
            Some(at) if at > 0 => (label[..at].trim().to_string(), Some(label[at..].trim().to_string()).filter(|c| !c.is_empty())),
            _ => (label, None),
        };
        if it.cursor {
            selected = i;
        }
        let description = (!it.description.is_empty()).then(|| it.description.join("\n")).or(column);
        let role = if it.pseudo && is_pseudo_item(&label) { OptionRole::Submit } else { role_of(&label, key.as_deref()) };
        out.push(PromptOption { index: i, label, description, role, key, checked });
    }
    (out, selected, multi)
}

fn hash_id(parts: &[&str]) -> String {
    // FNV-1a, 64 bits: stable across runs and builds.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in p.bytes().chain(std::iter::once(0x1f)) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{h:016x}")
}

pub(crate) fn finish(mut p: AgentPrompt) -> Option<AgentPrompt> {
    // A list of slash commands is the agent completing what is being typed.
    if p.options.iter().all(|o| o.label.starts_with('/')) {
        return None;
    }
    let labels: Vec<String> = p
        .options
        .iter()
        .map(|o| if o.role == OptionRole::Text { "<text>".to_string() } else { o.label.clone() })
        .collect();
    let step = p.step.as_ref().map(|s| s.index.to_string()).unwrap_or_default();
    let detail = format!("{:?}{:?}", p.detail, p.notes);
    let kind = format!("{:?}", p.kind);
    let mut form: Vec<&str> = vec![p.agent.as_deref().unwrap_or(""), &kind, &p.title, &step];
    form.extend(labels.iter().map(String::as_str));
    p.form_id = hash_id(&form);
    let mut parts: Vec<&str> = vec![p.agent.as_deref().unwrap_or(""), &kind, &p.title, p.question.as_deref().unwrap_or(""), &step, &detail];
    parts.extend(labels.iter().map(String::as_str));
    p.id = hash_id(&parts);
    Some(p)
}

impl AgentPrompt {
    /// Whether an answer given for the question `id` (of form `form_id`) is meant for this one.
    pub fn answers(&self, id: &str, form_id: Option<&str>) -> bool {
        self.id == id || (form_id == Some(self.form_id.as_str()) && !matches!(self.kind, PromptKind::Permission | PromptKind::Trust | PromptKind::Plan))
    }
}

/// The lines of a screen text, without the empty ones at its end.
fn screen_lines(screen: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    lines
}

/// What the screen asks, for `agent` (`None`: whichever agent draws it). `cols` is the
/// terminal's width (wrapped lines are joined back).
pub fn parse(agent: Option<AgentKind>, screen: &str, cols: usize) -> Option<AgentPrompt> {
    let lines = screen_lines(screen);
    if lines.is_empty() {
        return None;
    }
    let cols = cols.max(20);
    let try_claude = || claude(&lines, cols);
    let try_codex = || codex(&lines, cols);
    let try_agy = || antigravity(&lines, cols);
    let found = match agent {
        Some(AgentKind::Claude) => try_claude(),
        Some(AgentKind::Codex) => try_codex(),
        Some(AgentKind::Antigravity) => try_agy(),
        _ => try_claude().or_else(try_codex).or_else(try_agy),
    };
    found.and_then(finish)
}

/// The last line (within the bottom `within` lines) that `pred` takes.
fn anchor(lines: &[&str], within: usize, pred: impl Fn(&str) -> bool) -> Option<usize> {
    let lo = lines.len().saturating_sub(within);
    (lo..lines.len()).rev().find(|&i| pred(lines[i].trim()))
}

/// The lines above `top` back to the closest rule (`───`), non-empty, trimmed.
fn block_above(lines: &[&str], top: usize, max: usize) -> (usize, Vec<String>) {
    let mut i = top;
    let lo = top.saturating_sub(max);
    while i > lo && !is_rule(lines[i - 1]) {
        i -= 1;
    }
    let block = lines[i..top]
        .iter()
        .filter(|l| !is_dash_rule(l))
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    (i, block)
}

/// Text between the first pair of `╌` rules in `lines[from..to]` (a command, a diff).
fn dashed_detail(lines: &[&str], from: usize, to: usize) -> Option<(usize, usize, String)> {
    let a = (from..to).find(|&i| is_dash_rule(lines[i]))?;
    let b = (a + 1..to).find(|&i| is_dash_rule(lines[i]))?;
    let body: Vec<&str> = lines[a + 1..b].iter().map(|l| l.strip_prefix(' ').unwrap_or(l)).collect();
    let text = body.join("\n").trim_matches('\n').to_string();
    (!text.trim().is_empty()).then_some((a, b, text))
}

fn looks_like_diff(text: &str) -> bool {
    text.lines().any(|l| {
        let t = l.trim_start();
        let after_num = t.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start();
        (after_num.starts_with('+') || after_num.starts_with('-')) && t.chars().next().is_some_and(|c| c.is_ascii_digit())
    })
}

// ----- Claude Code ---------------------------------------------------------------------------------

fn claude_footer(t: &str) -> bool {
    let l = t.to_lowercase();
    l.starts_with("esc to cancel")
        || l.starts_with("enter to confirm")
        || l.starts_with("enter to select")
        || l.contains("· enter to save")
        || l.starts_with("enter to save")
        || l.starts_with("ctrl+g to edit in vim")
        || l.starts_with("press enter to continue")
}

fn claude(lines: &[&str], cols: usize) -> Option<AgentPrompt> {
    // The review of a question's answers has no key line under its list.
    let a = anchor(lines, 8, claude_footer).or_else(|| anchor(lines, 14, |t| t == "Review your answers").map(|_| lines.len()))?;
    let hint = lines.get(a).map(|l| l.trim().trim_end_matches('·').trim().to_string()).filter(|h| !h.is_empty());
    // The plan's footer names the plan file, on its line or the next.
    let plan_path = lines[a.min(lines.len())..]
        .iter()
        .flat_map(|l| l.split_whitespace())
        .find(|w| w.ends_with(".md") && w.contains(".claude/plans/"))
        .map(str::to_string);
    let (list_top, items) = list_above(lines, a, &['❯'], cols, 40, false)?;
    let (options, selected, multi) = options_from(&items, false);
    let (rule_at, block) = block_above(lines, list_top, 60);
    let all = lines.join("\n");
    let mut p = AgentPrompt {
        id: String::new(),
        form_id: String::new(),
        kind: PromptKind::Select,
        agent: Some("claude".into()),
        title: String::new(),
        question: None,
        notes: Vec::new(),
        detail: None,
        detail_kind: None,
        step: None,
        multi,
        options,
        selected,
        input: None,
        can_cancel: hint.as_deref().is_none_or(|h| h.to_lowercase().contains("esc")),
        hint,
    };
    if all.contains("Quick safety check") || block.iter().any(|l| l.contains("trust this folder")) || p.options.iter().any(|o| o.label.contains("I trust this folder")) {
        p.kind = PromptKind::Trust;
        p.title = "Trust this folder?".into();
        let ws = (0..list_top).find(|&i| lines[i].trim() == "Accessing workspace:");
        if let Some(w) = ws {
            let path: String = lines[w + 1..list_top]
                .iter()
                .map(|l| l.trim())
                .skip_while(|l| l.is_empty())
                .take_while(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("");
            if !path.is_empty() {
                p.detail = Some(path);
                p.detail_kind = Some(DetailKind::Text);
            }
        }
        p.notes = block
            .iter()
            .filter(|l| !l.starts_with('/') && *l != "Accessing workspace:" && *l != "Security guide")
            .cloned()
            .collect();
        return Some(p);
    }
    if let Some(ready) = (rule_at.saturating_sub(80)..list_top).rev().find(|&i| lines[i].trim() == "Ready to code?") {
        p.kind = PromptKind::Plan;
        p.title = "Ready to code?".into();
        p.question = block.last().cloned();
        // The plan as drawn (it may be cut at the bottom; the file has all of it).
        let from = (ready..list_top).find(|&i| is_dash_rule(lines[i])).map_or(ready + 1, |i| i + 1);
        let to = (from..list_top).find(|&i| is_rule(lines[i]) && !is_dash_rule(lines[i])).unwrap_or(list_top);
        let shown: Vec<&str> = lines[from..to]
            .iter()
            .map(|l| l.trim())
            .filter(|l| *l != "↓" && *l != "↑")
            .collect();
        let shown = shown.join("\n").trim().to_string();
        let full = plan_path.as_deref().and_then(read_plan_file);
        p.detail = full.or(Some(shown).filter(|s| !s.is_empty()));
        p.detail_kind = Some(DetailKind::Plan);
        if let Some(path) = plan_path {
            p.notes = vec![path];
        }
        for o in &mut p.options {
            if o.role == OptionRole::Neutral && o.label.to_lowercase().starts_with("yes") {
                o.role = OptionRole::Allow;
            }
        }
        return Some(p);
    }
    // AskUserQuestion: tabs (`☐ Color  ☐ Toppings  ✔ Submit`), or a single `☐ Name`.
    let tabs = (rule_at..list_top).find(|&i| {
        let t = lines[i].trim();
        (t.starts_with('←') || t.starts_with('☐') || t.starts_with('☒')) && (t.contains('☐') || t.contains('☒'))
    });
    let review = block.iter().any(|l| l == "Review your answers");
    if tabs.is_some() || review || p.hint.as_deref().is_some_and(|h| h.starts_with("Enter to select")) {
        p.kind = PromptKind::Question;
        if let Some(t) = tabs {
            let (labels, answered) = claude_tabs(lines[t]);
            let total = labels.len();
            p.title = lines[t + 1..list_top].iter().map(|l| l.trim())
                .filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
            let index = if review { total } else { answered.iter().position(|a| !a).unwrap_or(total.saturating_sub(1)) };
            // The tab being answered is the first not done, unless a later one was opened: the
            // question's text is the truth, so `index` only orders the chips.
            p.step = (total > 1 || review).then_some(PromptStep { index: index.min(total), total, labels, answered });
        }
        if review {
            p.title = "Review your answers".into();
            let from = (rule_at..list_top).find(|&i| lines[i].trim() == "Review your answers").map_or(list_top, |i| i + 1);
            p.notes = lines[from..list_top].iter().map(|l| l.trim()).filter(|l| !l.is_empty()).map(str::to_string).collect();
            for o in &mut p.options {
                if o.label.starts_with("Submit") {
                    o.role = OptionRole::Submit;
                }
            }
        } else if p.title.is_empty() {
            p.title = block.last().cloned().unwrap_or_default();
        }
        return Some(p);
    }
    // A permission: a heading after the rule, maybe lines about it, the command or change
    // between `╌` rules, then "Do you want to …?".
    let ask_line = block.iter().rposition(|l| l.starts_with("Do you want to") || l.ends_with('?'));
    if let Some(q) = ask_line.filter(|_| block.first().is_some_and(|h| !h.ends_with('?')) || block.len() > 1) {
        p.kind = PromptKind::Permission;
        p.title = block.first().cloned().unwrap_or_default();
        p.question = Some(block[q].clone());
        if let Some((d0, _, text)) = dashed_detail(lines, rule_at, list_top) {
            // A change to a file (`1 -old`/`1 +new`), a new file's text, or a command.
            let about_file = p.title.to_lowercase().contains("file");
            p.detail_kind = Some(if looks_like_diff(&text) {
                DetailKind::Diff
            } else if about_file {
                DetailKind::Text
            } else {
                DetailKind::Command
            });
            p.detail = Some(text);
            // Lines between the heading and the detail (what it does), not the tip.
            p.notes = lines[rule_at..d0]
                .iter()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty() && !l.starts_with("Tip:"))
                .skip(1)
                .map(str::to_string)
                .collect();
        } else {
            p.notes = block.get(1..q).unwrap_or_default().iter().filter(|l| !l.starts_with("Tip:")).cloned().collect();
        }
        if p.title.starts_with("Do you want to") {
            p.title = "Permission".into();
        }
        return Some(p);
    }
    p.kind = PromptKind::Select;
    p.title = block.first().cloned().unwrap_or_else(|| "Choose".into());
    p.notes = block.iter().skip(1).cloned().collect();
    Some(p)
}

/// `←  ☐ Color  ☒ Toppings  ✔ Submit  →` → (["Color", "Toppings"], [false, true]).
fn claude_tabs(line: &str) -> (Vec<String>, Vec<bool>) {
    let mut labels = Vec::new();
    let mut answered = Vec::new();
    let t = line.trim().trim_start_matches('←').trim_end_matches('→').trim();
    let mut rest = t;
    while let Some(pos) = rest.find(['☐', '☒']) {
        let mark = rest[pos..].chars().next().unwrap_or('☐');
        let after = &rest[pos + mark.len_utf8()..];
        let end = after.find(['☐', '☒', '✔']).unwrap_or(after.len());
        let label = after[..end].trim().to_string();
        if !label.is_empty() {
            labels.push(label);
            answered.push(mark == '☒');
        }
        rest = &after[end..];
    }
    (labels, answered)
}

/// The plan file Claude Code names under its prompt (`~/.claude/plans/…md`), at most 64 KB.
fn read_plan_file(shown: &str) -> Option<String> {
    let rel = shown.strip_prefix("~/")?;
    if !rel.starts_with(".claude/plans/") || rel.contains("..") {
        return None;
    }
    let path = crate::paths::home_dir().join(rel);
    let meta = std::fs::metadata(&path).ok()?;
    if meta.len() > 64 * 1024 {
        return None;
    }
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

// ----- Codex ---------------------------------------------------------------------------------------

fn codex_footer(t: &str) -> bool {
    let l = t.to_lowercase();
    l.starts_with("press enter to confirm")
        || ((l.starts_with("enter ") || l.contains("· enter ")) && l.contains("esc "))
}

fn codex(lines: &[&str], cols: usize) -> Option<AgentPrompt> {
    let a = anchor(lines, 6, codex_footer)?;
    let hint = Some(lines[a].trim().to_string());
    let (list_top, items) = list_above(lines, a, &['›'], cols, 30, true)?;
    let (options, selected, multi) = options_from(&items, true);
    let mut p = AgentPrompt {
        id: String::new(),
        form_id: String::new(),
        kind: PromptKind::Select,
        agent: Some("codex".into()),
        title: String::new(),
        question: None,
        notes: Vec::new(),
        detail: None,
        detail_kind: None,
        step: None,
        multi,
        options,
        selected,
        input: None,
        can_cancel: true,
        hint,
    };
    // The block above the list (its lines may have a blank between them), up to two blank
    // lines or a history line (`• `, `› `).
    let mut top = list_top;
    let mut blanks = 0;
    while top > 0 {
        let t = lines[top - 1].trim();
        if t.is_empty() {
            blanks += 1;
            if blanks >= 3 && top < list_top {
                break;
            }
            top -= 1;
            continue;
        }
        blanks = 0;
        if t.starts_with("• ") || t.starts_with("› ") || t.starts_with("■ ") || t.starts_with("✗ ") {
            break;
        }
        top -= 1;
        if list_top - top > 24 {
            break;
        }
    }
    // An approval starts at its question; the change it is about is drawn above it.
    if let Some(q) = (list_top.saturating_sub(16)..list_top).rev().find(|&i| lines[i].trim_start().starts_with("Would you like to")) {
        top = q;
    }
    let block: Vec<String> = lines[top..list_top].iter().map(|l| l.trim()).filter(|l| !l.is_empty()).map(str::to_string).collect();
    let first = block.first().cloned().unwrap_or_default();
    if let Some(q) = block.iter().position(|l| l.starts_with("Would you like to run")) {
        p.kind = PromptKind::Permission;
        p.title = "Run command".into();
        p.question = Some(block[q].clone());
        // The command: from its `$ ` line to the list (a long one goes on over several lines).
        match block[q + 1..].iter().position(|l| l.starts_with("$ ")) {
            Some(c) => {
                let c = q + 1 + c;
                p.notes = block[q + 1..c].to_vec();
                let mut cmd: Vec<String> = block[c..].to_vec();
                cmd[0] = cmd[0].trim_start_matches("$ ").to_string();
                p.detail = Some(cmd.join("\n"));
                p.detail_kind = Some(DetailKind::Command);
            }
            None => p.notes = block[q + 1..].to_vec(),
        }
        return Some(p);
    }
    if let Some(q) = block.iter().position(|l| l.starts_with("Would you like to make")) {
        p.kind = PromptKind::Permission;
        p.title = "Edit files".into();
        p.question = Some(block[q].clone());
        p.notes = block[q + 1..].to_vec();
        // The change, drawn just above: from the `• Added/Edited/Deleted …` line.
        let from = (top.saturating_sub(40)..top).rev().find(|&i| {
            let t = lines[i].trim_start();
            ["• Added ", "• Edited ", "• Deleted ", "• Updated ", "• Proposed "].iter().any(|p| t.starts_with(p))
        });
        if let Some(f) = from {
            let body: Vec<&str> = lines[f..top]
                .iter()
                .map(|l| l.trim_end())
                .filter(|l| !l.trim().is_empty() && l.trim() != "+ Show details")
                .collect();
            let text = body
                .iter()
                .map(|l| l.strip_prefix("• ").or_else(|| l.strip_prefix("    ")).unwrap_or(l))
                .collect::<Vec<_>>()
                .join("\n");
            p.detail = Some(text);
            p.detail_kind = Some(DetailKind::Diff);
        }
        return Some(p);
    }
    if first.contains("Trust this folder?") || block.iter().any(|l| l.starts_with("Trust this folder?")) {
        p.kind = PromptKind::Trust;
        p.title = "Trust this folder?".into();
        let path_from = block.iter().position(|l| l == "Folder access");
        let trust_at = block.iter().position(|l| l.starts_with("Trust this folder?")).unwrap_or(block.len());
        if let Some(f) = path_from
            && f < trust_at
        {
            let path = block[f + 1..trust_at].join("");
            if !path.is_empty() {
                p.detail = Some(path);
                p.detail_kind = Some(DetailKind::Text);
            }
        }
        let rest = block[trust_at..].join(" ");
        p.notes = vec![rest.trim_start_matches("Trust this folder?").trim().to_string()].into_iter().filter(|s| !s.is_empty()).collect();
        for o in &mut p.options {
            if o.label.starts_with("Trust") {
                o.role = OptionRole::Allow;
            } else if o.role == OptionRole::Neutral {
                o.role = OptionRole::Deny;
            }
        }
        return Some(p);
    }
    if first.starts_with("Update available") {
        p.kind = PromptKind::Update;
        p.title = first.clone();
        p.notes = block[1..].to_vec();
        for o in &mut p.options {
            o.role = if o.label.starts_with("Update now") { OptionRole::Allow } else { OptionRole::Neutral };
        }
        return Some(p);
    }
    p.title = if first.is_empty() { "Choose".into() } else { first };
    p.notes = block.iter().skip(1).cloned().collect();
    Some(p)
}

// ----- Antigravity CLI -----------------------------------------------------------------------------

fn agy_footer(t: &str) -> bool {
    let l = t.to_lowercase();
    l.starts_with("↑/↓ navigate") || l.starts_with("keyboard: ↑/↓") || l.starts_with("enter submit · esc back") || l.starts_with("↑/↓")
}

fn antigravity(lines: &[&str], cols: usize) -> Option<AgentPrompt> {
    let a = anchor(lines, 6, agy_footer)?;
    let hint = Some(lines[a].split_whitespace().collect::<Vec<_>>().join(" "));
    // The completion of a slash command being typed is not a question.
    if hint.as_deref().is_some_and(|h| h.contains("tab Complete")) {
        return None;
    }
    // A write-in field open under the list: "Your answer:" and what was typed.
    let mut end = a;
    let mut input = None;
    if let Some(y) = (a.saturating_sub(8)..a).rev().find(|&i| lines[i].trim() == "Your answer:") {
        input = Some(lines[y + 1..a].iter().map(|l| l.trim()).collect::<Vec<_>>().join("\n").trim().to_string());
        end = y;
    }
    let (list_top, items) = list_above(lines, end, &['>'], cols, 40, true)?;
    let (options, selected, multi) = options_from(&items, false);
    let mut p = AgentPrompt {
        id: String::new(),
        form_id: String::new(),
        kind: PromptKind::Select,
        agent: Some("antigravity".into()),
        title: String::new(),
        question: None,
        notes: Vec::new(),
        detail: None,
        detail_kind: None,
        step: None,
        multi,
        options,
        selected,
        input,
        can_cancel: true,
        hint,
    };
    let (rule_at, block) = block_above(lines, list_top, 40);
    let first = block.first().cloned().unwrap_or_default();
    if block.iter().any(|l| l.starts_with("Do you trust the contents")) || p.options.iter().any(|o| o.label.contains("I trust this folder")) {
        p.kind = PromptKind::Trust;
        p.title = "Trust this folder?".into();
        if let Some(w) = block.iter().position(|l| l == "Accessing workspace:") {
            let q = block[w + 1..]
                .iter()
                .position(|l| l.starts_with("Do you trust"))
                .map_or(block.len(), |off| w + 1 + off);
            let path = block[w + 1..q].join("");
            if !path.is_empty() {
                p.detail = Some(path);
                p.detail_kind = Some(DetailKind::Text);
            }
        }
        p.notes = block.iter().filter(|l| l.starts_with("Antigravity CLI requires")).cloned().collect();
        return Some(p);
    }
    if let Some(r) = block.iter().position(|l| l == "Requesting permission for:") {
        p.kind = PromptKind::Permission;
        // The kind of tool is named just above the rule ("Command").
        let tool = (rule_at.saturating_sub(2)..rule_at).rev().map(|i| lines[i].trim()).find(|l| !l.is_empty() && !is_rule(l));
        p.title = tool.map_or_else(|| "Permission".to_string(), str::to_string);
        let q = block.len() - 1;
        p.question = (q > r).then(|| block[q].clone());
        let body = &block[r + 1..q.max(r + 1)];
        if !body.is_empty() {
            let text = body.join("\n");
            p.detail_kind = Some(if looks_like_diff(&text) { DetailKind::Diff } else { DetailKind::Command });
            p.detail = Some(text);
        }
        if p.title == "Command" {
            p.title = "Run command".into();
        }
        return Some(p);
    }
    if let Some(at) = block.iter().rposition(|l| l.starts_with("Question ")) {
        let qline = block[at..].join(" ");
        // "Question 1/2: Which size?"
        let rest = &qline["Question ".len()..];
        let (frac, text) = rest.split_once(':').unwrap_or((rest, ""));
        let (n, m) = frac.split_once('/').unwrap_or(("1", "1"));
        let (n, m) = (n.trim().parse::<usize>().unwrap_or(1), m.trim().parse::<usize>().unwrap_or(1));
        p.kind = PromptKind::Question;
        p.title = text.trim().to_string();
        if m > 1 {
            p.step = Some(PromptStep { index: n.saturating_sub(1), total: m, labels: Vec::new(), answered: Vec::new() });
        }
        return Some(p);
    }
    p.title = if first.is_empty() { "Choose".into() } else { first };
    p.notes = block.iter().skip(1).filter(|l| !l.starts_with("Search:")).cloned().collect();
    Some(p)
}

// ----- What the agent is doing ---------------------------------------------------------------------

// Login failures may leave an interactive CLI alive without a usable turn or
// any hook. Match only known UI diagnostics and never send their text upstream.
pub fn worker_failure(agent: AgentKind, screen: &str) -> Option<&'static str> {
    match agent {
        AgentKind::Claude if screen.lines().any(|line| {
            let line = line.trim_start().trim_start_matches('\u{23bf}').trim_start();
            line.starts_with("OAuth token revoked") && line.contains("Please run /login")
        }) => Some("authentication"),
        AgentKind::Gemini if screen.contains("Failed to sign in. Message: This client is no longer supported")
            && screen.contains("Sign in with Google") => Some("unsupported_client"),
        _ => None,
    }
}

// Only the home screen has this placeholder. The in-session composer uses
// different hints, and the shortcut row can disappear on narrow terminals.
pub fn opencode_blank_editor(screen: &str) -> bool {
    screen.lines().rev().any(|line| {
        line.trim_start().strip_prefix('\u{2503}').is_some_and(|s| s.trim_start().starts_with("Ask anything"))
    })
}

/// The agent's activity, mode and model from its status lines.
pub fn activity(agent: Option<AgentKind>, screen: &str) -> AgentActivity {
    let lines = screen_lines(screen);
    let mut out = AgentActivity::default();
    let bottom: Vec<&str> = lines.iter().rev().take(14).copied().collect();
    match agent {
        Some(AgentKind::OpenCode) => {
            out.working = bottom.iter().take(3).any(|line| line.contains("esc interrupt") && line.contains("commands"));
        }
        Some(AgentKind::Devin) => {
            out.working = bottom.iter().take(7).any(|line| {
                line.trim_start().starts_with("\u{276d} Guide Devin while it works")
                    || line.trim_end().ends_with("(esc twice to interrupt)")
            });
        }
        Some(AgentKind::Claude) => {
            if let Some(f) = bottom.iter().find(|l| l.contains("shift+tab to cycle") || l.contains("mode on") || l.contains("? for shortcuts") || l.contains("esc to interrupt")) {
                out.working = f.contains("esc to interrupt");
                for m in ["auto mode", "plan mode", "manual mode", "accept edits", "bypass permissions"] {
                    if f.contains(m) {
                        out.mode = Some(m.to_string());
                    }
                }
            }
            if out.working
                && let Some(s) = bottom.iter().find(|l| {
                    let t = l.trim_start();
                    t.chars().next().is_some_and(|c| "·✢✳✶✻✽*".contains(c)) && t.contains('…')
                })
            {
                let t = s.trim_start();
                let body = t[t.chars().next().map_or(0, char::len_utf8)..].trim();
                let (label, detail) = match body.split_once(" (") {
                    Some((l, d)) => (l.to_string(), Some(d.trim_end_matches(')').to_string())),
                    None => (body.to_string(), None),
                };
                out.label = Some(label);
                out.detail = detail;
            }
            if let Some(h) = lines.iter().take(6).find(|l| l.contains(" with ") && l.contains(" effort")) {
                let t = h.trim().trim_start_matches(|c: char| !c.is_alphanumeric());
                out.model = t.split(" · ").next().map(str::to_string);
            }
        }
        Some(AgentKind::Codex) => {
            if let Some(w) = bottom.iter().find(|l| l.trim_start().starts_with("• Working") || (l.contains("esc to interrupt") && l.trim_start().starts_with('•'))) {
                out.working = true;
                let t = w.trim_start().trim_start_matches("• ");
                let (label, detail) = match t.split_once(" (") {
                    Some((l, d)) => (l.to_string(), Some(d.trim_end_matches(')').replace(" • esc to interrupt", ""))),
                    None => (t.to_string(), None),
                };
                out.label = Some(label);
                out.detail = detail.filter(|d| !d.is_empty());
            }
            if let Some(pos) = lines.iter().rposition(|l| l.trim_start().starts_with("› ")) {
                let next = lines[pos + 1..].iter().map(|l| l.trim()).find(|l| !l.is_empty());
                if let Some(m) = next.filter(|l| l.contains(" · ")) {
                    out.model = m.split(" · ").next().map(str::to_string);
                }
            }
        }
        Some(AgentKind::Antigravity) => {
            if let Some(f) = bottom.first() {
                let l = f.trim();
                out.working = l.starts_with("esc to cancel");
                if let Some((_, right)) = l.rsplit_once("   ") {
                    let parts: Vec<&str> = right.trim().split(" · ").collect();
                    if parts.len() >= 2 {
                        out.mode = Some(parts[0].to_string());
                        out.model = Some(parts[1..].join(" · "));
                    }
                }
            }
            if out.working
                && let Some(s) = bottom.iter().find(|l| l.trim_start().chars().next().is_some_and(|c| ('\u{2800}'..='\u{28ff}').contains(&c)))
            {
                let t = s.trim_start();
                out.label = Some(t[t.chars().next().map_or(0, char::len_utf8)..].trim().to_string());
            }
        }
        _ => {}
    }
    out
}

// ----- Answering -----------------------------------------------------------------------------------

/// One step of an answer, run against the live screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Move the cursor to option `n` (re-read after each key).
    Goto(usize),
    /// Keys as they are (Enter, Space, Esc).
    Keys(Vec<u8>),
    /// Text typed in.
    Type(String),
    /// Wait this long.
    Pause(u64),
    /// Wait until the question is gone (or another one is asked), at most this many ms.
    WaitGone(u64),
    /// Wait until an open text field shows, at most this many ms.
    WaitInput(u64),
}

pub const ENTER: &[u8] = b"\r";
pub const ESC: &[u8] = b"\x1b";
pub const UP: &[u8] = b"\x1b[A";
pub const DOWN: &[u8] = b"\x1b[B";

/// The steps that give `prompt` the answer: option `option` (with `text` for a typed answer or a
/// note after a No), the options to tick in a list of several (`checked`), or Esc (`cancel`).
pub fn answer_steps(prompt: &AgentPrompt, option: Option<usize>, text: Option<&str>, checked: Option<&[usize]>, cancel: bool) -> Result<Vec<Step>, String> {
    let agy = prompt.agent.as_deref() == Some("antigravity");
    let text = text.map(str::trim).filter(|t| !t.is_empty());
    if cancel {
        return Ok(vec![Step::Keys(ESC.to_vec())]);
    }
    if text.is_some_and(|s| s.contains(char::is_control))
        || prompt.input.as_deref().is_some_and(|s| !s.is_empty())
        || prompt.multi != checked.is_some()
        || checked.is_some_and(|v| v.is_empty() || v.len() > prompt.options.len() || option.is_some() || text.is_some()
            || v.iter().enumerate().any(|(n,&i)| v[..n].contains(&i) || !prompt.options.get(i).is_some_and(|o| o.checked.is_some() && o.role != OptionRole::Text)))
    { return Err("Invalid answer".into()); }
    let mut steps = Vec::new();
    if prompt.multi
        && let Some(want) = checked
    {
        for o in &prompt.options {
            let Some(on) = o.checked else { continue };
            if o.role == OptionRole::Text {
                continue;
            }
            if want.contains(&o.index) != on {
                steps.push(Step::Goto(o.index));
                steps.push(Step::Keys(if agy { b" ".to_vec() } else { ENTER.to_vec() }));
                steps.push(Step::Pause(120));
            }
        }
        // Claude Code sends the ticks with its "Submit" line; Antigravity CLI with Enter.
        if let Some(submit) = prompt.options.iter().find(|o| o.role == OptionRole::Submit && o.checked.is_none()) {
            steps.push(Step::Goto(submit.index));
        }
        steps.push(Step::Keys(ENTER.to_vec()));
        return Ok(steps);
    }
    let i = option.ok_or("no option chosen")?;
    let o = prompt.options.get(i).ok_or("no such option")?;
    match (o.role, text) {
        (OptionRole::Text, None) => return Err("this answer needs text".into()),
        (OptionRole::Text, Some(t)) => {
            steps.push(Step::Goto(i));
            if agy && prompt.input.is_none() {
                // Antigravity CLI opens a field first (Enter on an open one would send it empty).
                steps.push(Step::Keys(ENTER.to_vec()));
                steps.push(Step::WaitInput(2000));
            }
            steps.push(Step::Type(t.to_string()));
            steps.push(Step::Pause(250));
            steps.push(Step::Keys(ENTER.to_vec()));
        }
        (OptionRole::Deny, Some(t)) => {
            // No, then what to do instead in the agent's prompt.
            steps.push(Step::Goto(i));
            steps.push(Step::Keys(ENTER.to_vec()));
            steps.push(Step::WaitGone(6000));
            steps.push(Step::Pause(300));
            steps.push(Step::Type(t.to_string()));
            steps.push(Step::Pause(250));
            steps.push(Step::Keys(ENTER.to_vec()));
        }
        (_, Some(_)) => return Err("Bad text".into()),
        _ => {
            steps.push(Step::Goto(i));
            steps.push(Step::Keys(ENTER.to_vec()));
        }
    }
    Ok(steps)
}

/// The option an Approve button means: the first plain Yes (else the first allowing one).
pub fn approve_option(prompt: &AgentPrompt) -> Option<usize> {
    prompt
        .options
        .iter()
        .find(|o| o.role == OptionRole::Allow)
        .or_else(|| prompt.options.iter().find(|o| o.role == OptionRole::AllowAlways))
        .map(|o| o.index)
}

/// The option a Reject button means (None: Esc).
pub fn reject_option(prompt: &AgentPrompt) -> Option<usize> {
    prompt.options.iter().find(|o| o.role == OptionRole::Deny).map(|o| o.index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/agent_screens").join(format!("{name}.txt"));
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn get(agent: AgentKind, name: &str) -> AgentPrompt {
        parse(Some(agent), &screen(name), 126).unwrap_or_else(|| panic!("no prompt in {name}"))
    }

    fn labels(p: &AgentPrompt) -> Vec<&str> {
        p.options.iter().map(|o| o.label.as_str()).collect()
    }

    fn roles(p: &AgentPrompt) -> Vec<OptionRole> {
        p.options.iter().map(|o| o.role).collect()
    }

    use OptionRole::*;

    #[test]
    fn idle_and_working_screens_ask_nothing() {
        for (agent, name) in [
            (AgentKind::Claude, "claude-idle"),
            (AgentKind::Claude, "claude-idle-default"),
            (AgentKind::Claude, "claude-idle-plan"),
            (AgentKind::Claude, "claude-working"),
            (AgentKind::Claude, "claude-after-esc"),
            (AgentKind::Claude, "claude-ask-done"),
            (AgentKind::Claude, "claude-ask-after-typed"),
            (AgentKind::Claude, "claude-plan-esc"),
            (AgentKind::Claude, "claude-slash-typed"),
            (AgentKind::Codex, "codex-idle"),
            (AgentKind::Codex, "codex-working"),
            (AgentKind::Codex, "codex-after-esc"),
            (AgentKind::Codex, "codex-slash-typed"),
            (AgentKind::Antigravity, "agy-idle"),
            (AgentKind::Antigravity, "agy-idle-default"),
            (AgentKind::Antigravity, "agy-working"),
            (AgentKind::Antigravity, "agy-after-esc"),
            (AgentKind::Antigravity, "agy-ask-done"),
            (AgentKind::Antigravity, "agy-ask2-after"),
            (AgentKind::Antigravity, "agy-ask2-done"),
            (AgentKind::Antigravity, "agy-perm-write"),
            (AgentKind::Antigravity, "agy-slash-menu"),
            (AgentKind::Antigravity, "agy-slash-typed"),
        ] {
            assert_eq!(parse(Some(agent), &screen(name), 126), None, "{name}");
            // Not taken for another agent's question either.
            assert_eq!(parse(None, &screen(name), 126), None, "{name} (any agent)");
        }
    }

    #[test]
    fn claude_trust_defaults_to_no_so_approve_picks_yes() {
        let p = get(AgentKind::Claude, "claude-trust");
        assert_eq!(p.kind, PromptKind::Trust);
        assert_eq!(labels(&p), ["No, exit", "Yes, I trust this folder"]);
        assert_eq!(roles(&p), [Deny, Allow]);
        assert_eq!(p.selected, 0);
        assert!(p.detail.as_deref().unwrap().ends_with("proj-claude"), "{:?}", p.detail);
        assert_eq!(approve_option(&p), Some(1));
        let down = get(AgentKind::Claude, "claude-trust-down");
        assert_eq!(down.selected, 1);
        assert_eq!(down.id, p.id, "the cursor is not part of the id");
        assert_eq!(answer_steps(&p, Some(1), None, None, false).unwrap(), [Step::Goto(1), Step::Keys(ENTER.to_vec())]);
    }

    #[test]
    fn a_long_command_or_plan_change_invalidates_an_old_answer() {
        for kind in [PromptKind::Permission, PromptKind::Plan] {
            let mut prompt = get(AgentKind::Claude, "claude-perm-bash");
            prompt.kind = kind;
            let prefix = "same ".repeat(100);
            prompt.detail = Some(format!("{prefix}first"));
            let first = finish(prompt).unwrap();
            let mut changed = first.clone();
            changed.detail = Some(format!("{prefix}second"));
            let second = finish(changed).unwrap();
            assert_eq!(first.form_id, second.form_id);
            assert!(!second.answers(&first.id, Some(&first.form_id)));
        }
    }

    #[test]
    fn claude_permissions_for_commands_and_edits() {
        let p = get(AgentKind::Claude, "claude-perm-bash");
        assert_eq!(p.kind, PromptKind::Permission);
        assert_eq!(p.title, "Bash command");
        assert_eq!(p.question.as_deref(), Some("Do you want to proceed?"));
        assert_eq!(p.detail.as_deref(), Some("touch made_by_bash.txt"));
        assert_eq!(p.detail_kind, Some(DetailKind::Command));
        assert_eq!(p.notes, ["Create empty file made_by_bash.txt"]);
        assert_eq!(p.options.len(), 4);
        assert_eq!(p.options[0].label, "Yes");
        assert!(p.options[1].label.starts_with("Yes, and always allow access to /Users/dev/projects/demo/"), "{}", p.options[1].label);
        assert!(p.options[1].label.ends_with("from this project"), "wrapped label joined: {}", p.options[1].label);
        assert_eq!(roles(&p), [Allow, AllowAlways, AllowAlways, Deny]);
        assert_eq!(p.selected, 0);
        assert!(p.can_cancel);
        assert_eq!(get(AgentKind::Claude, "claude-perm-bash-down2").selected, 2);

        let w = get(AgentKind::Claude, "claude-perm-write");
        assert_eq!(w.title, "Overwrite file");
        assert_eq!(w.question.as_deref(), Some("Do you want to overwrite hello.py?"));
        assert_eq!(w.detail_kind, Some(DetailKind::Diff));
        assert!(w.detail.as_deref().unwrap().contains("+print('hi')"));
        assert_eq!(roles(&w), [Allow, AllowAlways, Deny]);
        let e = get(AgentKind::Claude, "claude-perm-edit");
        assert_eq!(e.title, "Edit file");
        assert_eq!(e.question.as_deref(), Some("Do you want to make this edit to hello.py?"));
        assert!(e.detail.as_deref().unwrap().contains("+print('hello')"));
        assert_eq!(reject_option(&e), Some(2));
        // No with a note: No, then the note typed into the agent's prompt.
        let s = answer_steps(&e, Some(2), Some("use print(\"hello\")"), None, false).unwrap();
        assert_eq!(s[..3], [Step::Goto(2), Step::Keys(ENTER.to_vec()), Step::WaitGone(6000)]);
        assert!(s.contains(&Step::Type("use print(\"hello\")".into())));
    }

    #[test]
    fn wrapped_questions_preserve_the_distinguishing_suffix() {
        for (agent, name, original) in [
            (AgentKind::Claude, "claude-ask-q1", "Which color do you like?"),
            (AgentKind::Antigravity, "agy-ask2-q1", "Which size?"),
        ] {
            let first = screen(name).replace(original, "Which option for\n  project A?");
            let second = first.replace("project A?", "project B?");
            let a = parse(Some(agent), &first, 40).unwrap();
            let b = parse(Some(agent), &second, 40).unwrap();
            assert_eq!(a.title, "Which option for project A?");
            assert_ne!(a.id, b.id);
        }
    }

    #[test]
    fn claude_questions_single_multi_review_and_typed() {
        let q1 = get(AgentKind::Claude, "claude-ask-q1");
        assert_eq!(q1.kind, PromptKind::Question);
        assert_eq!(q1.title, "Which color do you like?");
        assert_eq!(labels(&q1), ["Red", "Green", "Blue", "Type something", "Chat about this"]);
        assert_eq!(roles(&q1), [Neutral, Neutral, Neutral, Text, Chat]);
        assert_eq!(q1.options[0].description.as_deref(), Some("Warm and bold, like fire or ripe tomatoes."));
        let step = q1.step.as_ref().unwrap();
        assert_eq!((step.index, step.total), (0, 2));
        assert_eq!(step.labels, ["Color", "Toppings"]);
        assert!(!q1.multi);
        assert_eq!(get(AgentKind::Claude, "claude-ask-q1-down").selected, 1);

        let q2 = get(AgentKind::Claude, "claude-ask-q2");
        assert_eq!(q2.title, "Which toppings do you want?");
        assert!(q2.multi);
        assert_eq!(labels(&q2), ["Cheese", "Ham", "Olives", "Type something", "Submit", "Chat about this"]);
        assert_eq!(q2.options[0].checked, Some(false));
        assert_eq!(q2.options[4].role, Submit);
        assert_eq!(q2.step.as_ref().unwrap().index, 1);
        let t3 = get(AgentKind::Claude, "claude-ask-q2-toggle3");
        assert_eq!(t3.options.iter().map(|o| o.checked).collect::<Vec<_>>()[..3], [Some(true), Some(false), Some(true)]);
        assert_eq!(t3.selected, 2);
        assert_eq!(t3.id, q2.id);
        // Tick Cheese and Olives from nothing: two toggles, then Submit.
        let s = answer_steps(&q2, None, None, Some(&[0, 2]), false).unwrap();
        assert_eq!(
            s,
            [
                Step::Goto(0),
                Step::Keys(ENTER.to_vec()),
                Step::Pause(120),
                Step::Goto(2),
                Step::Keys(ENTER.to_vec()),
                Step::Pause(120),
                Step::Goto(4),
                Step::Keys(ENTER.to_vec())
            ]
        );

        let r = get(AgentKind::Claude, "claude-ask-review");
        assert_eq!(r.title, "Review your answers");
        assert_eq!(labels(&r), ["Submit answers", "Cancel"]);
        assert_eq!(roles(&r), [Submit, Cancel]);
        assert!(r.notes.iter().any(|n| n.contains("Green")));

        let typed = get(AgentKind::Claude, "claude-ask-typed");
        assert_eq!(typed.title, "Which name should the greeting use?");
        assert_eq!(typed.options[2].role, Neutral, "the typed text shows as the label");
        let sel = get(AgentKind::Claude, "claude-ask-typesel");
        assert_eq!(sel.options[2].role, Text);
        assert_eq!(sel.selected, 2);
        assert_eq!(
            answer_steps(&sel, Some(2), Some("Citra"), None, false).unwrap(),
            [Step::Goto(2), Step::Type("Citra".into()), Step::Pause(250), Step::Keys(ENTER.to_vec())]
        );
        assert!(answer_steps(&sel, Some(2), None, None, false).is_err());
    }

    #[test]
    fn claude_plan_and_model_menu() {
        let p = get(AgentKind::Claude, "claude-plan");
        assert_eq!(p.kind, PromptKind::Plan);
        assert_eq!(labels(&p), ["Yes, and use auto mode", "Yes, manually approve edits", "Tell Claude what to change"]);
        assert_eq!(roles(&p), [Allow, Allow, Text]);
        assert_eq!(p.options[2].description.as_deref(), Some("shift+tab to approve with this feedback"));
        assert!(p.detail.as_deref().unwrap().contains("print('Hello Citra')"), "{:?}", p.detail);
        assert_eq!(p.detail_kind, Some(DetailKind::Plan));
        assert_eq!(get(AgentKind::Claude, "claude-plan-down").selected, 1);

        let m = get(AgentKind::Claude, "claude-model-menu");
        assert_eq!(m.kind, PromptKind::Select);
        assert_eq!(m.title, "Select model");
        assert_eq!(m.options.len(), 6, "{:?}", labels(&m));
        assert!(m.options[1].label.starts_with("Opus 5.5"));
        assert_eq!(m.selected, 1);
    }

    #[test]
    fn codex_approvals_trust_update_and_menu() {
        let x = get(AgentKind::Codex, "codex-perm-exec");
        assert_eq!(x.kind, PromptKind::Permission);
        assert_eq!(x.title, "Run command");
        assert_eq!(x.detail.as_deref(), Some("curl -sI https://example.com"));
        assert!(x.notes.iter().any(|n| n.starts_with("Reason: ")));
        assert_eq!(labels(&x)[0], "Yes, proceed");
        assert_eq!(x.options.iter().map(|o| o.key.as_deref()).collect::<Vec<_>>(), [Some("y"), Some("p"), Some("esc")]);
        assert_eq!(roles(&x), [Allow, AllowAlways, Deny]);
        assert_eq!(get(AgentKind::Codex, "codex-perm-exec-down").selected, 1);

        let long = get(AgentKind::Codex, "codex-perm-long");
        assert_eq!(long.detail.as_deref().map(|d| d.lines().count()), Some(3), "{:?}", long.detail);
        assert!(long.detail.as_deref().unwrap().starts_with("python3 -c 'from pathlib import Path;"));
        assert!(long.detail.as_deref().unwrap().ends_with("p.write_text(\"print(1)\\n\")'"));
        assert_eq!(long.notes.len(), 2, "{:?}", long.notes);
        assert_eq!(long.options.len(), 3);
        assert_eq!(long.options[1].key.as_deref(), Some("p"), "the key at the end of a wrapped label");
        assert!(long.options[1].label.contains("x.py"), "{}", long.options[1].label);
        assert_eq!(long.options[1].description, None);
        assert_eq!(roles(&long), [Allow, AllowAlways, Deny]);

        let e = get(AgentKind::Codex, "codex-perm-patch");
        assert_eq!(e.title, "Edit files");
        assert_eq!(e.detail_kind, Some(DetailKind::Diff));
        assert!(e.detail.as_deref().unwrap().contains("1 +print('hi')"), "{:?}", e.detail);
        assert!(e.notes.iter().any(|n| n.starts_with("Destination: ")));
        assert_eq!(roles(&e), [Allow, AllowAlways, Deny]);

        let t = get(AgentKind::Codex, "codex-trust");
        assert_eq!(t.kind, PromptKind::Trust);
        assert_eq!(roles(&t), [Allow, Deny]);
        assert!(t.detail.as_deref().unwrap().ends_with("proj-codex"));

        let u = get(AgentKind::Codex, "codex-update");
        assert_eq!(u.kind, PromptKind::Update);
        assert_eq!(labels(&u), ["Update now (runs `brew upgrade --cask codex`)", "Skip", "Skip until next version"]);
        assert_eq!(roles(&u), [Allow, Neutral, Neutral]);

        let m = get(AgentKind::Codex, "codex-model-menu");
        assert_eq!(m.kind, PromptKind::Select);
        assert_eq!(m.title, "Select Model and Effort");
        assert_eq!(m.options.len(), 3);
    }

    #[test]
    fn antigravity_permission_questions_writein_and_menu() {
        let t = get(AgentKind::Antigravity, "agy-trust");
        assert_eq!(t.kind, PromptKind::Trust);
        assert_eq!(labels(&t), ["Yes, I trust this folder", "No, exit"]);
        assert_eq!(roles(&t), [Allow, Deny]);

        let x = get(AgentKind::Antigravity, "agy-perm-exec");
        assert_eq!(x.kind, PromptKind::Permission);
        assert_eq!(x.title, "Run command");
        assert_eq!(x.question.as_deref(), Some("Run this command?"));
        assert_eq!(x.detail.as_deref(), Some("curl -sI https://example.com"));
        assert_eq!(roles(&x), [Allow, AllowAlways, AllowAlways, Deny]);
        assert_eq!(get(AgentKind::Antigravity, "agy-perm-exec-down").selected, 1);

        let q = get(AgentKind::Antigravity, "agy-ask");
        assert_eq!(q.kind, PromptKind::Question);
        assert_eq!(q.title, "Which color do you like?");
        assert_eq!(labels(&q), ["Red", "Green", "Blue", "Write-in"]);
        assert_eq!(q.options[3].role, Text);
        assert_eq!(q.step, None);

        let q1 = get(AgentKind::Antigravity, "agy-ask2-q1");
        assert_eq!(q1.step.as_ref().map(|s| (s.index, s.total)), Some((0, 2)));
        assert_eq!(q1.title, "Which size?");
        let w = get(AgentKind::Antigravity, "agy-ask2-writein-sel");
        assert_eq!(
            answer_steps(&w, Some(2), Some("Medium"), None, false).unwrap(),
            [Step::Goto(2), Step::Keys(ENTER.to_vec()), Step::WaitInput(2000), Step::Type("Medium".into()), Step::Pause(250), Step::Keys(ENTER.to_vec())]
        );
        let open = get(AgentKind::Antigravity, "agy-ask2-writein-open");
        assert_eq!(open.input.as_deref(), Some(""));
        // The field is open already: the text goes straight in.
        assert_eq!(
            answer_steps(&open, Some(2), Some("Medium"), None, false).unwrap(),
            [Step::Goto(2), Step::Type("Medium".into()), Step::Pause(250), Step::Keys(ENTER.to_vec())]
        );
        assert_eq!(get(AgentKind::Antigravity, "agy-ask2-writein-typed").input.as_deref(), Some("Medium"));

        let q2 = get(AgentKind::Antigravity, "agy-ask2-q2");
        assert!(q2.multi);
        assert_eq!(q2.step.as_ref().map(|s| s.index), Some(1));
        assert_eq!(labels(&q2), ["Cheese", "Ham", "Olives", "Write-in"]);
        let two = get(AgentKind::Antigravity, "agy-ask2-q2-two");
        assert_eq!(two.options.iter().map(|o| o.checked).collect::<Vec<_>>()[..3], [Some(true), Some(false), Some(true)]);
        // Space toggles, Enter sends them all.
        let s = answer_steps(&q2, None, None, Some(&[1]), false).unwrap();
        assert_eq!(s, [Step::Goto(1), Step::Keys(b" ".to_vec()), Step::Pause(120), Step::Keys(ENTER.to_vec())]);

        let m = get(AgentKind::Antigravity, "agy-model-menu");
        assert_eq!(m.kind, PromptKind::Select);
        assert_eq!(m.title, "Switch Model");
        assert_eq!(m.options.len(), 9, "{:?}", labels(&m));
        assert_eq!(m.selected, 0);
    }

    #[test]
    fn any_agent_reads_each_agents_prompts() {
        for name in ["claude-perm-bash", "codex-perm-exec", "agy-perm-exec", "claude-ask-q2", "agy-ask2-q2", "codex-trust", "agy-trust"] {
            let p = parse(None, &screen(name), 126).unwrap_or_else(|| panic!("{name}"));
            assert!(p.options.len() >= 2, "{name}");
        }
    }

    #[test]
    fn worker_login_failures_require_provider_diagnostics() {
        let claude = "  \u{23bf} \u{a0}OAuth token revoked \u{b7} Please run /login";
        let gemini = " 1. Sign in with Google\nFailed to sign in. Message: This client is no longer supported for Gemini Code Assist";
        assert_eq!(worker_failure(AgentKind::Claude, claude), Some("authentication"));
        assert_eq!(worker_failure(AgentKind::Gemini, gemini), Some("unsupported_client"));
        assert_eq!(worker_failure(AgentKind::Claude, "Task: OAuth token revoked Please run /login"), None);
        assert_eq!(worker_failure(AgentKind::Gemini, "1. Sign in with Google"), None);
        assert_eq!(worker_failure(AgentKind::Devin, claude), None);
    }

    #[test]
    fn activity_lines_per_agent() {
        let loading = "OpenCode\nStarting MCP servers";
        let ready = "  \u{2503}  Ask anything\u{2026} \"Fix broken tests\"\n  \u{2503}  Build auto\n  tab agents  ctrl+p commands";
        let working = "  esc interrupt        11.2K (6%)  ctrl+p commands    \u{2022} OpenCode 1.19.5";
        assert!(!opencode_blank_editor(loading));
        assert!(opencode_blank_editor(ready));
        assert!(!activity(Some(AgentKind::OpenCode), ready).working);
        assert!(activity(Some(AgentKind::OpenCode), working).working);

        let w = activity(Some(AgentKind::Claude), &screen("claude-working"));
        assert!(w.working);
        assert_eq!(w.label.as_deref(), Some("Orbiting…"));
        assert_eq!(w.detail.as_deref(), Some("2s · ↓ 74 tokens"));
        assert_eq!(w.mode.as_deref(), Some("auto mode"));
        assert_eq!(w.model.as_deref(), Some("Opus 5.5 with xhigh effort"));
        let i = activity(Some(AgentKind::Claude), &screen("claude-idle-plan"));
        assert!(!i.working);
        assert_eq!(i.mode.as_deref(), Some("plan mode"));

        let c = activity(Some(AgentKind::Codex), &screen("codex-working"));
        assert!(c.working);
        assert_eq!(c.label.as_deref(), Some("Working"));
        assert_eq!(c.detail.as_deref(), Some("2s"));
        assert_eq!(c.model.as_deref(), Some("GPT-6-Luna low"));
        assert!(!activity(Some(AgentKind::Codex), &screen("codex-idle")).working);

        let a = activity(Some(AgentKind::Antigravity), &screen("agy-working"));
        assert!(a.working);
        assert_eq!(a.label.as_deref(), Some("Generating..."));
        assert_eq!(a.mode.as_deref(), Some("accept-edits"));
        assert_eq!(a.model.as_deref(), Some("Gemini 4 Neon · xhigh"));
        let ai = activity(Some(AgentKind::Antigravity), &screen("agy-idle-default"));
        assert!(!ai.working);
        assert_eq!(ai.mode.as_deref(), Some("auto"));
    }

    #[test]
    fn edge_case_malformed_screens_never_panic_on_slice_bounds() {
        // Claude permission where ask_line is at index 0 with another line after it.
        let claude_q0 = "Do you want to proceed?\nextra note\n❯ 1. Yes\n  2. No\nEsc to cancel";
        let _ = parse(Some(AgentKind::Claude), claude_q0, 80);

        // Codex trust screen where "Folder access" appears AFTER "Trust this folder?".
        let codex_rev = "Trust this folder?\nFolder access\n/tmp/work\n› 1. Trust\n  2. Quit\nPress enter to confirm";
        let p = parse(Some(AgentKind::Codex), codex_rev, 80).expect("codex trust parses without panic");
        assert_eq!(p.kind, PromptKind::Trust);

        // Antigravity trust screen where "Do you trust" appears BEFORE "Accessing workspace:".
        let agy_rev = "Do you trust the contents of this folder?\nAccessing workspace:\n/tmp/work\n> 1. Yes, I trust this folder\n  2. No\n↑/↓ navigate";
        let p = parse(Some(AgentKind::Antigravity), agy_rev, 80).expect("agy trust parses without panic");
        assert_eq!(p.kind, PromptKind::Trust);
        assert_eq!(p.detail.as_deref(), Some("/tmp/work"));
    }
}
#[cfg(test)]
mod debug_dump {
    /// Writes what the companion sends for each screen in `tests/agent_screens` to `$OUT` (the
    /// phone app's test fixtures are made from these).
    #[test]
    #[ignore]
    fn export_json() {
        let out = std::path::PathBuf::from(std::env::var("OUT").unwrap());
        std::fs::create_dir_all(&out).unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/agent_screens");
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
        names.sort();
        for path in names {
            let name = path.file_stem().unwrap().to_string_lossy().to_string();
            let slug = name.split('-').next().unwrap();
            let agent = tc_core::agent::AgentKind::from_slug(if slug == "agy" { "antigravity" } else { slug });
            let s = std::fs::read_to_string(&path).unwrap();
            let v = serde_json::json!({
                "agent": agent.map(|a| a.slug()),
                "output": s,
                "prompt": super::parse(agent, &s, 126),
                "activity": super::activity(agent, &s),
            });
            std::fs::write(out.join(format!("{name}.json")), serde_json::to_string_pretty(&v).unwrap()).unwrap();
        }
    }

    #[test]
    #[ignore]
    fn dump() {
        let name = std::env::var("FIX").unwrap();
        let agent = tc_core::agent::AgentKind::from_slug(&std::env::var("AG").unwrap());
        let s = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/agent_screens").join(format!("{name}.txt"))).unwrap();
        println!("{:#?}", super::parse(agent, &s, 126));
        println!("{:#?}", super::activity(agent, &s));
    }
}
