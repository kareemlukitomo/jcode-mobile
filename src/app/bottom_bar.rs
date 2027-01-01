//! The persistent bottom bar: two compact rows in the style of the terminal
//! footer, always visible above the keyboard.
//!
//! Row 1 names the build, the model, the effort and the account limits.
//! Row 2 names the session, the folder, the Git state and the context use.
//! Presentation only, so the visible text is testable without a window.

use crate::labels::pretty_model;

/// What a tap on a bar cell does. A cell without one is read-only text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    /// Open the model sheet.
    Model,
    /// Ask the server to compact this session.
    Compact,
    /// Copy the full session name.
    CopySession,
    /// Open the Git changes sheet.
    Git,
}

pub(super) struct Cell {
    pub(super) id: &'static str,
    pub(super) text: String,
    pub(super) action: Option<Action>,
    /// Shows at the warning color, for a limit close to zero.
    pub(super) tight: bool,
}

impl Cell {
    fn text(id: &'static str, text: impl Into<String>, action: Option<Action>) -> Self {
        Self { id, text: text.into(), action, tight: false }
    }

    fn tight(mut self, tight: bool) -> Self {
        self.tight = tight;
        self
    }
}

pub(super) struct Row {
    pub(super) cells: Vec<Cell>,
}

/// The facts one bar frame shows. A `None` value is hidden, never invented.
pub(super) struct Facts<'a> {
    pub(super) version: &'a str,
    pub(super) model: Option<&'a str>,
    pub(super) effort: Option<&'a str>,
    /// Account limits as the panel names them, with the share left.
    pub(super) limits: &'a [(String, u8)],
    pub(super) session: Option<&'a str>,
    pub(super) folder: Option<&'a str>,
    pub(super) git: Option<&'a str>,
    pub(super) context: Option<&'a str>,
}

/// `session_hibiscus_1798824002739_178f32877287bfbf` reads `Hibiscus`.
/// Anything else keeps a short prefix so two sessions stay apart.
pub(super) fn session_label(id: &str) -> String {
    let parts: Vec<&str> = id.split('_').collect();
    if parts.len() >= 4
        && parts[0] == "session"
        && !parts[1].is_empty()
        && parts[1].chars().all(|c| c.is_ascii_alphabetic())
    {
        let name = parts[1];
        let mut chars = name.chars();
        let mut label = String::new();
        if let Some(first) = chars.next() {
            label.extend(first.to_uppercase());
            label.push_str(chars.as_str());
        }
        if !label.is_empty() {
            return label;
        }
    }
    id.chars().take(8).collect()
}

pub(super) fn build(facts: &Facts<'_>) -> [Row; 2] {
    let mut top = vec![Cell::text("bar-version", facts.version, None)];
    if let Some(model) = facts.model.filter(|m| !m.trim().is_empty()) {
        top.push(Cell::text("bar-model", pretty_model(Some(model)), Some(Action::Model)));
    }
    if let Some(effort) = facts.effort.filter(|e| !e.trim().is_empty()) {
        top.push(Cell::text("bar-effort", effort.trim(), None));
    }
    for (label, left) in facts.limits.iter().take(2) {
        let label = label.trim();
        if label.is_empty() {
            continue;
        }
        top.push(
            Cell::text("bar-limit", format!("{label} {left}%"), None).tight(*left <= 25),
        );
    }
    let mut bottom = Vec::new();
    if let Some(session) = facts.session.filter(|s| !s.trim().is_empty()) {
        bottom.push(Cell::text(
            "bar-session",
            session_label(session),
            Some(Action::CopySession),
        ));
    }
    if let Some(folder) = facts.folder.filter(|f| !f.trim().is_empty()) {
        bottom.push(Cell::text("bar-folder", folder.trim(), None));
    }
    if let Some(git) = facts.git.filter(|g| !g.trim().is_empty()) {
        bottom.push(Cell::text("bar-git", git.trim(), Some(Action::Git)));
    }
    if let Some(context) = facts.context.filter(|c| !c.trim().is_empty()) {
        bottom.push(Cell::text("bar-context", context.trim(), Some(Action::Compact)));
    }
    [Row { cells: top }, Row { cells: bottom }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(row: &Row) -> Vec<&str> {
        row.cells.iter().map(|c| c.text.as_str()).collect()
    }

    #[test]
    fn rows_show_the_live_facts_in_order() {
        let limits = [("5h".to_string(), 80u8), ("7d".to_string(), 24u8)];
        let facts = Facts {
            version: "0.1.0 #87",
            model: Some("claude-opus-5-6"),
            effort: Some("low"),
            limits: &limits,
            session: Some("session_hibiscus_1798824002739_178f32877287bfbf"),
            folder: Some("jcode-mobile"),
            git: Some("main"),
            context: Some("Ctx 6%"),
        };
        let [top, bottom] = build(&facts);
        assert_eq!(texts(&top), ["0.1.0 #87", "Opus 5.6", "low", "5h 80%", "7d 24%"]);
        assert_eq!(texts(&bottom), ["Hibiscus", "jcode-mobile", "main", "Ctx 6%"]);
        assert_eq!(top.cells[1].action, Some(Action::Model));
        assert_eq!(bottom.cells[0].action, Some(Action::CopySession));
        assert_eq!(bottom.cells[2].action, Some(Action::Git));
        assert_eq!(bottom.cells[3].action, Some(Action::Compact));
        assert!(top.cells.iter().all(|c| !c.tight));
    }

    #[test]
    fn missing_facts_are_hidden_and_tight_limits_mark_the_warning() {
        let limits = [("5h".to_string(), 12u8)];
        let facts = Facts {
            version: "0.1.0",
            model: None,
            effort: None,
            limits: &limits,
            session: None,
            folder: None,
            git: None,
            context: None,
        };
        let [top, bottom] = build(&facts);
        assert_eq!(texts(&top), ["0.1.0", "5h 12%"]);
        assert!(top.cells[1].tight);
        assert!(bottom.cells.is_empty(), "an empty row draws nothing");
    }

    #[test]
    fn session_names_stay_short_and_distinct() {
        assert_eq!(session_label("session_hibiscus_1798824002739_abc"), "Hibiscus");
        assert_eq!(session_label("session_mouse_1_2"), "Mouse");
        assert_eq!(session_label("plain-id-1234"), "plain-id");
        assert_eq!(session_label("session__1_2"), "session_");
    }
}
