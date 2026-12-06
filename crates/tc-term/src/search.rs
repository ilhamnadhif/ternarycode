//! Searching a terminal's screen and scrollback (FR-T6): plain text, case-insensitive unless the
//! query has capitals, from the bottom up as terminals usually do.

use std::collections::HashSet;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::Term;
use alacritty_terminal::term::search::{Match, RegexSearch};

use crate::core::{Listener, TermShared};

/// The query as a regular expression matching it literally.
pub fn escape(query: &str) -> String {
    let mut out = String::with_capacity(query.len() * 2);
    for c in query.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The next match before (`backward`) or after `from`; from the bottom (or top) when `from` is
/// `None`. Wraps around.
pub fn find(shared: &TermShared, query: &str, from: Option<&Match>, backward: bool) -> Option<Match> {
    let mut regex = compile(query)?;
    next(&shared.term.lock(), &mut regex, from, backward)
}

fn compile(query: &str) -> Option<RegexSearch> {
    if query.is_empty() {
        return None;
    }
    RegexSearch::new(&escape(query)).ok()
}

fn next(term: &Term<Listener>, regex: &mut RegexSearch, from: Option<&Match>, backward: bool) -> Option<Match> {
    // A match kept from before may point past the grid now (the pane got narrower, the
    // scrollback was cleared, a program switched screens): searched from the end then.
    let inside = |p: &Point| p.line >= term.topmost_line() && p.line <= term.bottommost_line() && p.column <= term.last_column();
    let from = from.filter(|m| inside(m.start()) && inside(m.end()));
    let origin = match (from, backward) {
        (Some(m), true) => {
            let p = *m.start();
            if p.column.0 > 0 {
                Point::new(p.line, Column(p.column.0 - 1))
            } else if p.line <= term.topmost_line() {
                // Before the oldest line: go round to the end.
                Point::new(term.bottommost_line(), term.last_column())
            } else {
                Point::new(p.line - 1, term.last_column())
            }
        }
        (Some(m), false) => {
            let p = *m.end();
            p.add(term, alacritty_terminal::index::Boundary::None, 1)
        }
        (None, true) => Point::new(term.bottommost_line(), term.last_column()),
        (None, false) => Point::new(term.topmost_line(), Column(0)),
    };
    // Match `Side` to `Direction` so `Term::search_next`'s `expand_wide(origin, direction)`
    // never shifts `origin` past the compared endpoint of an adjacent wide-character match.
    let (direction, side) = if backward {
        (Direction::Left, Side::Left)
    } else {
        (Direction::Right, Side::Right)
    };
    term.search_next(regex, origin, direction, side, None)
}

/// Up to `limit` matches, newest first, each with its line of text. One hold of the lock and
/// one compiled query for all of them: output arriving in between would move the lines, and
/// the wrap-around would no longer be seen.
pub fn find_all(shared: &TermShared, query: &str, limit: usize) -> Vec<(Match, String)> {
    let mut out: Vec<(Match, String)> = Vec::new();
    let Some(mut regex) = compile(query) else {
        return out;
    };
    let term = shared.term.lock();
    let mut seen: HashSet<(i32, usize, i32, usize)> = HashSet::new();
    let mut from: Option<Match> = None;
    while out.len() < limit {
        let Some(m) = next(&term, &mut regex, from.as_ref(), true) else { break };
        let key = (m.start().line.0, m.start().column.0, m.end().line.0, m.end().column.0);
        if !seen.insert(key) {
            break; // wrapped around
        }
        let text = line_text(&term, m.start().line.0);
        out.push((m.clone(), text));
        from = Some(m);
    }
    out
}

fn line_text(term: &Term<Listener>, line: i32) -> String {
    let row = &term.grid()[alacritty_terminal::index::Line(line)];
    let cols = term.columns();
    let mut start = 0;
    while start < cols {
        let cell = &row[Column(start)];
        if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) && !cell.c.is_whitespace() {
            break;
        }
        start += 1;
    }
    let mut end = cols;
    while end > start {
        let cell = &row[Column(end - 1)];
        if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) && !cell.c.is_whitespace() {
            break;
        }
        end -= 1;
    }
    let mut out = String::with_capacity(end.saturating_sub(start));
    for c in start..end {
        let cell = &row[Column(c)];
        if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            out.push(cell.c);
        }
    }
    out
}

/// Selects the match and scrolls it into view.
pub fn reveal(shared: &TermShared, m: &Match) {
    let mut term = shared.term.lock();
    let inside = |p: &Point| p.line >= term.topmost_line() && p.line <= term.bottommost_line() && p.column <= term.last_column();
    if !inside(m.start()) || !inside(m.end()) {
        return;
    }
    let mut sel = Selection::new(SelectionType::Simple, *m.start(), Side::Left);
    sel.update(*m.end(), Side::Right);
    term.selection = Some(sel);
    term.scroll_to_point(*m.start());
    shared.bump_revision();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Feeder, GridSize, new_terminal, term_config};
    use crate::scheme::SCHEMES;

    #[test]
    fn finds_newest_first_and_wraps() {
        let (shared, rx) = new_terminal(term_config(1000, Default::default(), false), GridSize { cols: 40, rows: 5 }, (&SCHEMES[0]).into());
        let mut f = Feeder::new(shared.clone(), rx);
        for i in 0..30 {
            f.feed(format!("line {i} {}\r\n", if i % 10 == 3 { "error: boom" } else { "ok" }).as_bytes());
        }
        let all = find_all(&shared, "Error", 10);
        // Capital letters make it case-sensitive: nothing.
        assert!(all.is_empty());
        let all = find_all(&shared, "error: boom", 10);
        let lines: Vec<&str> = all.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(lines, ["line 23 error: boom", "line 13 error: boom", "line 3 error: boom"]);
        // Regex characters are literal.
        assert!(find(&shared, "boom.", None, true).is_none());
        reveal(&shared, &all[2].0);
        assert!(shared.term.lock().selection.is_some());
        assert_eq!(escape("a.b*"), "a\\.b\\*");
    }

    /// The match the search bar keeps, after what it points into shrank: the next search
    /// starts from the end (it used to index past the grid and panic).
    #[test]
    fn a_kept_match_outside_the_grid_is_let_go() {
        let (shared, rx) = new_terminal(term_config(1000, Default::default(), false), GridSize { cols: 80, rows: 5 }, (&SCHEMES[0]).into());
        let mut f = Feeder::new(shared.clone(), rx);
        for i in 0..50 {
            f.feed(format!("{:>40} needle {i}\r\n", "").as_bytes());
        }
        let far = find(&shared, "needle 3", None, true).unwrap();
        assert!(far.start().column.0 >= 40);
        // Narrower: the kept match's columns are past the last one.
        crate::core::resize(&shared, GridSize { cols: 30, rows: 5 }, 8.0, 16.0);
        let _ = find(&shared, "needle", Some(&far), true);
        let _ = find(&shared, "needle", Some(&far), false);
        // The scrollback cleared: its line is gone.
        shared.term.lock().grid_mut().clear_history();
        let _ = find(&shared, "needle", Some(&far), true);
        let _ = find(&shared, "needle", Some(&far), false);
    }

    #[test]
    fn adjacent_wide_character_matches_are_all_found() {
        let (shared, rx) = new_terminal(term_config(1000, Default::default(), false), GridSize { cols: 40, rows: 5 }, (&SCHEMES[0]).into());
        let mut f = Feeder::new(shared.clone(), rx);
        f.feed("漢漢\r\na漢a漢\r\n".as_bytes());

        // Backward find_all must not skip the left adjacent wide-char match.
        let all = find_all(&shared, "漢", 10);
        assert_eq!(all.len(), 4, "{all:?}");
        let all_a = find_all(&shared, "a漢", 10);
        assert_eq!(all_a.len(), 2, "{all_a:?}");

        // Forward find starting from None (col 0 on a wide char) and stepping across adjacent wide chars.
        let m1 = find(&shared, "漢", None, false).unwrap();
        assert_eq!(m1.start().column, Column(0));
        let m2 = find(&shared, "漢", Some(&m1), false).unwrap();
        assert_eq!(m2.start().column, Column(2));
        let m3 = find(&shared, "漢", Some(&m2), false).unwrap();
        assert_ne!(m3, m1);
    }
}
