//! The persistent bottom bar: two compact rows in the style of the terminal
//! footer, always visible above the keyboard.
//!
//! Row 1 names the build, the model, the effort and the account limits.
//! Row 2 names the session, the folder, the Git state and the context use.
//! Presentation only, so the visible text is testable without a window.

use super::*;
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
    /// Account limits as the panel names them, with the share already used.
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
    for (label, used) in facts.limits.iter().take(2) {
        let label = label.trim();
        if label.is_empty() {
            continue;
        }
        top.push(
            Cell::text("bar-limit", format!("{label} {used}%"), None).tight(*used >= 75),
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

/// `0.1.0 #87`: the version and the build ordinal, nothing longer.
fn short_version() -> String {
    match jcode_mobile_core::crash::testflight_ordinal() {
        Some(ordinal) => format!("{} #{ordinal}", env!("CARGO_PKG_VERSION")),
        None => env!("CARGO_PKG_VERSION").to_string(),
    }
}

/// `Ctx 4%`, or the used tokens when the server reports no budget.
fn context_cell(window: jcode_mobile_core::session::ContextWindow) -> Option<String> {
    let used = window.used?;
    Some(match window.budget.filter(|&budget| budget > 0) {
        Some(budget) => {
            format!("Ctx {}%", (u128::from(used) * 100 / budget as u128).min(100))
        }
        None => format!("Ctx {used}"),
    })
}

/// The folder name of a working directory, never a full path.
fn folder_name(working_dir: Option<&str>) -> Option<&str> {
    let path = working_dir?.trim().trim_end_matches('/');
    let name = path.rsplit('/').next().unwrap_or(path);
    (!name.is_empty()).then_some(name)
}

impl MobileApp {
    /// The persistent bar under the composer: two compact rows of live facts in
    /// the style of the terminal footer. A value the server cannot supply stays
    /// out, and a tap on a cell opens what the cell names.
    pub(super) fn render_bottom_bar(
        &self,
        session: &SessionState,
        tab: u64,
        preview: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if preview || !self.self_hosted() || session.session_id.is_none()
            || session.computer_draft.is_some()
        {
            return div().into_any_element();
        }
        let now = super::sidebar::now_ms();
        let limits: Vec<(String, u8)> = self
            .composer_limits(session, tab, now)
            .map(|report| {
                report
                    .windows
                    .iter()
                    .map(|w| (w.label.clone(), 100u8.saturating_sub(w.left_pct)))
                    .collect()
            })
            .unwrap_or_else(|| super::provider_accounts::session_limits(session, now));
        let effort = session
            .reasoning_effort
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .or_else(|| {
                session
                    .serving_route
                    .as_ref()
                    .and_then(|route| route.reasoning_effort.as_deref())
            });
        let git = session
            .git_branch
            .as_ref()
            .map(|(_, branch)| branch.trim())
            .filter(|branch| !branch.is_empty());
        let context = context_cell(session.context_window);
        let version = short_version();
        let facts = Facts {
            version: &version,
            model: session.model_name.as_deref(),
            effort,
            limits: &limits,
            session: session.session_id.as_deref(),
            folder: folder_name(session.working_dir.as_deref().or(session.repo_root.as_deref())),
            git,
            context: context.as_deref(),
        };
        let rows = build(&facts);
        let mut column = div()
            .id("bottom-bar")
            .debug_selector(|| "bottom-bar".into())
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .w_full()
            .px(px(12.))
            .pb(px(2.));
        let mut nth = 0usize;
        for row in rows {
            if row.cells.is_empty() {
                continue;
            }
            let mut line = div()
                .flex()
                .items_center()
                .min_w_0()
                .w_full()
                .h(px(super::composer_context::line_height()))
                .gap(px(8.))
                .whitespace_nowrap()
                .overflow_hidden();
            for cell in row.cells {
                nth += 1;
                let id = cell.id;
                let index = nth as u64;
                let color = if cell.tight { t.warning } else { t.text_secondary };
                let mut element = div()
                    .id(gpui::ElementId::NamedInteger(id.into(), index))
                    .debug_selector(move || format!("{id}-{index}"))
                    .flex_none()
                    .min_w_0()
                    .overflow_hidden()
                    .child(label(cell.text, color, super::composer_context::FONT_SIZE));
                if let Some(action) = cell.action {
                    element = element
                        .cursor_pointer()
                        .active(|d| d.opacity(0.7))
                        .on_click(cx.listener(move |this, _, _, cx| this.bar_tap(action, cx)));
                }
                line = line.child(element);
            }
            column = column.child(line);
        }
        column.into_any_element()
    }

    fn bar_tap(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::Model => {
                haptics::play(Haptic::Light);
                self.open_model_picker(None, cx);
            }
            Action::Compact => {
                haptics::play(Haptic::Selection);
                self.send(|id| Request::Compact { id });
            }
            Action::CopySession => {
                if let Some(id) = self.session.session_id.clone() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(id));
                    haptics::play(Haptic::Success);
                    self.toast("Session ID copied");
                }
            }
            Action::Git => {
                haptics::play(Haptic::Light);
                self.open_git(cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(row: &Row) -> Vec<&str> {
        row.cells.iter().map(|c| c.text.as_str()).collect()
    }

    #[test]
    fn rows_show_the_live_facts_in_order() {
        let limits = [("5h".to_string(), 13u8), ("7d".to_string(), 76u8)];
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
        assert_eq!(texts(&top), ["0.1.0 #87", "Opus 5.6", "low", "5h 13%", "7d 76%"]);
        assert_eq!(texts(&bottom), ["Hibiscus", "jcode-mobile", "main", "Ctx 6%"]);
        assert_eq!(top.cells[1].action, Some(Action::Model));
        assert_eq!(bottom.cells[0].action, Some(Action::CopySession));
        assert_eq!(bottom.cells[2].action, Some(Action::Git));
        assert_eq!(bottom.cells[3].action, Some(Action::Compact));
        assert!(!top.cells[1].tight && !top.cells[2].tight);
        assert!(!top.cells[3].tight, "13% used is not tight");
        assert!(top.cells[4].tight, "76% used marks the warning");
    }

    #[test]
    fn missing_facts_are_hidden_and_tight_limits_mark_the_warning() {
        let limits = [("5h".to_string(), 88u8)];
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
        assert_eq!(texts(&top), ["0.1.0", "5h 88%"]);
        assert!(top.cells[1].tight);
        assert!(bottom.cells.is_empty(), "an empty row draws nothing");
    }

    #[test]
    fn the_context_cell_reads_as_a_short_share() {
        let window = |used, budget| jcode_mobile_core::session::ContextWindow { used, budget };
        assert_eq!(context_cell(window(Some(42_000), Some(1_000_000))).unwrap(), "Ctx 4%");
        assert_eq!(context_cell(window(Some(42_000), None)).unwrap(), "Ctx 42000");
        assert!(context_cell(window(None, Some(1_000_000))).is_none());
    }

    #[test]
    fn folders_read_as_their_last_name_only() {
        assert_eq!(folder_name(Some("/home/demo/jcode-mobile/")), Some("jcode-mobile"));
        assert_eq!(folder_name(Some("/repo")), Some("repo"));
        assert_eq!(folder_name(Some("/")), None);
        assert_eq!(folder_name(None), None);
    }

    #[test]
    fn session_names_stay_short_and_distinct() {
        assert_eq!(session_label("session_hibiscus_1798824002739_abc"), "Hibiscus");
        assert_eq!(session_label("session_mouse_1_2"), "Mouse");
        assert_eq!(session_label("plain-id-1234"), "plain-id");
        assert_eq!(session_label("session__1_2"), "session_");
    }
}
