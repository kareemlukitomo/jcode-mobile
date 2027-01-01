//! The persistent bottom bar: two compact rows in the style of the terminal
//! footer, always visible above the keyboard.
//!
//! Row 1 names the build, the model, the effort and the account limits.
//! Row 2 names the session, the folder, the Git state and the context use.
//! Presentation only, so the visible text is testable without a window.

use super::*;
use crate::labels::pretty_model;

/// Used share at which a limit or the context turns amber, then red.
const AMBER: u8 = 75;
const RED: u8 = 90;

/// What a tap on a bar cell does. A cell without one is read-only text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    /// Open the model sheet.
    Model,
    /// Ask the server for the usage report.
    Usage,
    /// Open the folder sheet.
    Folder,
    /// Ask for the compact confirmation.
    Compact,
    /// Copy the shown session name.
    CopySession,
    /// Open the Git changes sheet.
    Git,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Plain,
    /// The model keeps the pink of the old composer line.
    Model,
    Amber,
    Red,
}

pub(super) struct Cell {
    pub(super) id: &'static str,
    pub(super) text: String,
    pub(super) action: Option<Action>,
    pub(super) tone: Tone,
    /// Shorter cells drop first when the row is too narrow. Zero never drops,
    /// so the limits and the context stay whole.
    pub(super) shorten: u8,
}

impl Cell {
    fn text(id: &'static str, text: impl Into<String>, action: Option<Action>, shorten: u8) -> Self {
        Self { id, text: text.into(), action, tone: Tone::Plain, shorten }
    }

    fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

pub(super) struct Row {
    pub(super) cells: Vec<Cell>,
}

/// The facts one bar frame shows. A `None` value is hidden, never invented.
pub(super) struct Facts<'a> {
    /// Version the server reported on its last `/health` reply.
    pub(super) version: Option<&'a str>,
    pub(super) model: Option<&'a str>,
    pub(super) effort: Option<&'a str>,
    /// Account limits as the panel names them, with the share already used.
    pub(super) limits: &'a [(String, u8)],
    /// The session title the drawer shows, else its short name.
    pub(super) session: Option<&'a str>,
    pub(super) folder: Option<&'a str>,
    pub(super) git: Option<&'a str>,
    pub(super) context: Option<&'a str>,
}

/// Severity of a used share: amber from 75%, red from 90%.
pub(super) fn share_tone(used: u8) -> Tone {
    if used >= RED {
        Tone::Red
    } else if used >= AMBER {
        Tone::Amber
    } else {
        Tone::Plain
    }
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
    let mut top = Vec::new();
    if let Some(version) = facts.version.filter(|v| !v.trim().is_empty()) {
        top.push(Cell::text("bar-version", version.trim(), None, 1));
    }
    if let Some(model) = facts.model.filter(|m| !m.trim().is_empty()) {
        top.push(
            Cell::text("bar-model", pretty_model(Some(model)), Some(Action::Model), 2)
                .tone(Tone::Model),
        );
    }
    if let Some(effort) = facts.effort.filter(|e| !e.trim().is_empty()) {
        top.push(Cell::text("bar-effort", effort.trim(), Some(Action::Model), 3));
    }
    for (label, used) in facts.limits.iter().take(2) {
        let label = label.trim();
        if label.is_empty() {
            continue;
        }
        top.push(
            Cell::text("bar-limit", format!("{label} {used}%"), Some(Action::Usage), 0)
                .tone(share_tone(*used)),
        );
    }
    let mut bottom = Vec::new();
    if let Some(session) = facts.session.filter(|s| !s.trim().is_empty()) {
        bottom.push(Cell::text(
            "bar-session",
            session.trim(),
            Some(Action::CopySession),
            1,
        ));
    }
    if let Some(folder) = facts.folder.filter(|f| !f.trim().is_empty()) {
        bottom.push(Cell::text("bar-folder", folder.trim(), Some(Action::Folder), 2));
    }
    if let Some(git) = facts.git.filter(|g| !g.trim().is_empty()) {
        bottom.push(Cell::text("bar-git", git.trim(), Some(Action::Git), 3));
    }
    if let Some(context) = facts.context.filter(|c| !c.trim().is_empty()) {
        bottom.push(Cell::text("bar-context", context.trim(), Some(Action::Compact), 0));
    }
    [Row { cells: top }, Row { cells: bottom }]
}

/// Drop the shortest-priority cells until the row fits. The limits and the
/// context never drop.
pub(super) fn fit(rows: [Row; 2], available: f32, cell: f32) -> [Row; 2] {
    let width = |cells: &[Cell]| -> f32 {
        cells
            .iter()
            .map(|c| (c.text.chars().count() as f32 * cell).ceil())
            .sum::<f32>()
            + 8. * cells.len().saturating_sub(1) as f32
    };
    let shrink = |mut cells: Vec<Cell>| -> Vec<Cell> {
        while width(&cells) > available {
            let Some(drop) = cells
                .iter()
                .enumerate()
                .filter(|(_, c)| c.shorten > 0)
                .min_by_key(|(index, c)| (c.shorten, *index))
                .map(|(index, _)| index)
            else {
                break;
            };
            cells.remove(drop);
        }
        cells
    };
    let [top, bottom] = rows;
    [Row { cells: shrink(top.cells) }, Row { cells: shrink(bottom.cells) }]
}

/// The used share of the context window: `Ctx 4%`. An unknown budget hides it.
pub(super) fn context_cell(window: jcode_mobile_core::session::ContextWindow) -> Option<(String, Tone)> {
    let used = window.used?;
    let budget = window.budget.filter(|&budget| budget > 0)?;
    let pct = (u128::from(used) * 100 / budget as u128).min(100) as u8;
    Some((format!("Ctx {pct}%"), share_tone(pct)))
}

/// The folder name of a working directory, never a full path.
pub(super) fn folder_name(working_dir: Option<&str>) -> Option<&str> {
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if preview || !self.self_hosted() || session.computer_draft.is_some() {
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
        // The drawer shows the server's title. Fall back to the session name.
        let session_text = session
            .session_title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_owned)
            .or_else(|| session.session_id.as_deref().map(session_label));
        let git = self
            .git_info
            .snapshot
            .as_ref()
            .and_then(jcode_mobile_core::git_info::bar_summary)
            .filter(|_| self.server_git);
        let context = context_cell(session.context_window);
        let version = self.server_version.clone();
        let facts = Facts {
            version: version.as_deref(),
            model: session.model_name.as_deref(),
            effort,
            limits: &limits,
            session: session_text.as_deref(),
            folder: folder_name(session.working_dir.as_deref().or(session.repo_root.as_deref())),
            git: git.as_deref(),
            context: context.as_ref().map(|(text, _)| text.as_str()),
        };
        let content = (self.content_width() - 24.).max(0.);
        let cell = f32::from(crate::system::fs(super::composer_context::FONT_SIZE)) * 0.6;
        let rows = fit(build(&facts), content, cell);
        let ink = super::session_facts::Ink::new(t, None);
        let tone = |tone: Tone| match tone {
            Tone::Plain => t.text_secondary,
            Tone::Model => ink.model,
            Tone::Amber => t.warning,
            Tone::Red => t.error,
        };
        let row_height = COMPOSER_BUTTON_SIZE;
        let busy = session.is_processing;
        let mut column = div()
            .id("bottom-bar")
            .debug_selector(|| "bottom-bar".into())
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .w_full()
            .px(px(12.));
        let mut nth = 0usize;
        for (row_index, row) in rows.into_iter().enumerate() {
            if row.cells.is_empty() {
                continue;
            }
            let mut line = div()
                .flex()
                .items_center()
                .min_w_0()
                .w_full()
                .h(px(row_height))
                .gap(px(8.))
                .whitespace_nowrap()
                .overflow_hidden();
            for (cell_index, cell) in row.cells.into_iter().enumerate() {
                nth += 1;
                let id = cell.id;
                let index = nth as u64;
                let context_tone = if id == "bar-context" {
                    context.as_ref().map_or(Tone::Plain, |(_, tone)| *tone)
                } else {
                    cell.tone
                };
                // A busy session cannot compact, so its context cell reads idle.
                let dim = id == "bar-context" && busy;
                let color = tone(context_tone);
                let selector = format!("{id}-{row_index}-{cell_index}");
                let mut element = div()
                    .id(gpui::ElementId::NamedInteger(id.into(), index))
                    .debug_selector(move || selector.clone())
                    .flex_none()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .when(dim, |d| d.opacity(0.55))
                    .child(label(cell.text, color, super::composer_context::FONT_SIZE));
                if let Some(action) = cell.action {
                    element = element
                        .cursor_pointer()
                        .active(|d| d.opacity(0.7))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.bar_tap(action, window, cx)
                        }));
                }
                line = line.child(element);
            }
            column = column.child(line);
        }
        // The question covers the two rows instead of pushing the chat up, so
        // the reader does not move while it is open. It paints last.
        if self.bar_confirm {
            column = column.child(self.render_compact_confirm(busy, t, cx));
        }
        column.into_any_element()
    }

    /// The compaction question. It covers the two bar rows while it is open,
    /// so a tap on the context never compacts at once and the chat never moves.
    fn render_compact_confirm(&self, busy: bool, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let button = |id: &'static str, text: &'static str, strong: bool, t: &Theme| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .a11y_button(text)
                .flex_1()
                .min_w_0()
                .h(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .ink_border(999., if strong { t.border_focus } else { t.text_muted })
                .cursor_pointer()
                .child(label(text, if strong { t.text_strong } else { t.text_secondary }, 12.))
        };
        div()
            .id("bar-compact-confirm")
            .debug_selector(|| "bar-compact-confirm".into())
            .absolute()
            .left(px(12.))
            .right(px(12.))
            .bottom(px(2.))
            .h(px(2. * COMPOSER_BUTTON_SIZE))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(6.))
            .px(px(10.))
            .rounded(px(14.))
            .bg(t.raised)
            .ink_border(14., t.text_muted)
            .child(
                label(
                    if busy {
                        "A turn is running. Compact when it ends?"
                    } else {
                        "Compact this session?"
                    },
                    t.text_strong,
                    12.5,
                )
                .w_full()
                .text_center()
                .min_w_0(),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .w_full()
                    .child(button("bar-compact-cancel", "Cancel", false, t).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.bar_confirm = false;
                            cx.notify();
                        }),
                    ))
                    .child(
                        button("bar-compact-yes", "Compact", true, t)
                            .when(!busy, |d| d.bg(t.selection))
                            .when(busy, |d| d.opacity(0.45))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.session.is_processing {
                                    return;
                                }
                                haptics::play(Haptic::Selection);
                                this.bar_confirm = false;
                                this.send(|id| Request::Compact { id });
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn bar_tap(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Model => {
                haptics::play(Haptic::Light);
                self.open_model_picker(None, cx);
            }
            Action::Usage => {
                haptics::play(Haptic::Light);
                // Exactly the `/usage` path: the report lands in the transcript.
                self.session.usage_notice_wanted = true;
                self.send(|id| Request::AccountUsage { id });
            }
            Action::Folder => {
                haptics::play(Haptic::Light);
                window.blur(cx);
                self.open_dir_picker(window, cx);
            }
            Action::Compact => {
                if self.session.is_processing {
                    // The confirmation waits for the turn to end.
                    self.bar_confirm = true;
                    cx.notify();
                    return;
                }
                haptics::play(Haptic::Light);
                self.bar_confirm = true;
            }
            Action::CopySession => {
                let name = self
                    .session
                    .session_title
                    .as_deref()
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .map(str::to_owned)
                    .or_else(|| self.session.session_id.as_deref().map(session_label));
                if let Some(name) = name {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(name));
                    haptics::play(Haptic::Success);
                    self.toast("Session name copied");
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

    fn facts<'a>(limits: &'a [(String, u8)]) -> Facts<'a> {
        Facts {
            version: Some("v1.12.2-dev"),
            model: Some("claude-opus-5-6"),
            effort: Some("low"),
            limits,
            session: Some("Move4 delayed append"),
            folder: Some("jcode-mobile"),
            git: Some("master +1 ~1 ?1 ↑2 ↓1"),
            context: Some("Ctx 4%"),
        }
    }

    #[test]
    fn rows_show_the_live_facts_in_order() {
        let limits = [("5h".to_string(), 13u8), ("7d".to_string(), 77u8)];
        let [top, bottom] = build(&facts(&limits));
        assert_eq!(texts(&top), ["v1.12.2-dev", "Opus 5.6", "low", "5h 13%", "7d 77%"]);
        assert_eq!(
            texts(&bottom),
            ["Move4 delayed append", "jcode-mobile", "master +1 ~1 ?1 ↑2 ↓1", "Ctx 4%"]
        );
        assert_eq!(top.cells[1].tone, Tone::Model);
        assert_eq!(top.cells[1].action, Some(Action::Model));
        assert_eq!(top.cells[2].action, Some(Action::Model));
        assert_eq!(top.cells[3].tone, Tone::Plain);
        assert_eq!(top.cells[4].tone, Tone::Amber, "77% used is amber");
        assert_eq!(top.cells[3].action, Some(Action::Usage));
        assert_eq!(bottom.cells[0].action, Some(Action::CopySession));
        assert_eq!(bottom.cells[1].action, Some(Action::Folder));
        assert_eq!(bottom.cells[2].action, Some(Action::Git));
        assert_eq!(bottom.cells[3].action, Some(Action::Compact));
    }

    #[test]
    fn missing_facts_are_hidden_colour_follows_the_used_share() {
        let limits = [("5h".to_string(), 90u8)];
        let mut facts = facts(&limits);
        facts.model = None;
        facts.effort = None;
        facts.session = None;
        facts.folder = None;
        facts.git = None;
        facts.context = None;
        let [top, bottom] = build(&facts);
        assert_eq!(texts(&top), ["v1.12.2-dev", "5h 90%"]);
        assert_eq!(top.cells[1].tone, Tone::Red, "90% used is red");
        assert!(bottom.cells.is_empty(), "an empty row draws nothing");
        assert_eq!(share_tone(74), Tone::Plain);
        assert_eq!(share_tone(75), Tone::Amber);
        assert_eq!(share_tone(89), Tone::Amber);
        assert_eq!(share_tone(90), Tone::Red);
    }

    #[test]
    fn narrow_rows_drop_the_short_cells_before_the_limits_and_context() {
        let limits = [("5h".to_string(), 13u8), ("7d".to_string(), 77u8)];
        let rows = build(&facts(&limits));
        // Room for the limits and the context only: the rest drops.
        let [top, bottom] = fit(rows, 20., 6.3);
        assert_eq!(texts(&top), ["5h 13%", "7d 77%"]);
        assert_eq!(texts(&bottom), ["Ctx 4%"]);
        // A generous width keeps every cell.
        let rows = build(&facts(&limits));
        let [top, bottom] = fit(rows, 1000., 6.3);
        assert_eq!(texts(&top).len(), 5);
        assert_eq!(texts(&bottom).len(), 4);
    }

    #[test]
    fn the_context_cell_reads_as_a_short_share() {
        let window = |used, budget| jcode_mobile_core::session::ContextWindow { used, budget };
        assert_eq!(
            context_cell(window(Some(42_000), Some(1_000_000))).unwrap(),
            ("Ctx 4%".to_string(), Tone::Plain)
        );
        assert_eq!(
            context_cell(window(Some(800_000), Some(1_000_000))).unwrap(),
            ("Ctx 80%".to_string(), Tone::Amber)
        );
        assert_eq!(
            context_cell(window(Some(950_000), Some(1_000_000))).unwrap(),
            ("Ctx 95%".to_string(), Tone::Red)
        );
        assert!(context_cell(window(None, Some(1_000_000))).is_none());
        assert!(context_cell(window(Some(42_000), None)).is_none());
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
