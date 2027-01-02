//! The persistent bottom bar under the composer: two compact rows in the
//! style of the terminal footer, always visible above the keyboard.
//!
//! The text model lives in `jcode_mobile_core::bar`, so the fitting rules are
//! testable without a window. This module draws it and answers taps.

use super::*;
use crate::labels::pretty_model;
use jcode_mobile_core::bar::{self, Action, CELL_GAP, Facts, HIT_PAD, Tone};

/// Each row is one text line with a little padding. Two rows together stay
/// under 48 points including the composer padding. A larger text size grows
/// the band so the glyphs never clip.
const ROW_HEIGHT: f32 = 22.;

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
            .or_else(|| session.session_id.as_deref().map(bar::session_label));
        let git = self
            .git_info
            .snapshot
            .as_ref()
            .and_then(jcode_mobile_core::git_info::bar_summary)
            .filter(|_| self.server_git);
        // The history reply carries the prompt tokens but no budget, so the
        // phone remembers the last budget it saw for this model.
        let budget = session
            .context_window
            .budget
            .filter(|&budget| budget > 0)
            .map(|budget| budget as u64)
            .or_else(|| {
                session
                    .model_name
                    .as_deref()
                    .and_then(|model| self.prefs.model_budget(model))
            });
        let context = bar::context_cell(session.context_window.used, budget);
        let version = self.server_version.clone();
        let model = session
            .model_name
            .as_deref()
            .map(|model| pretty_model(Some(model)));
        let facts = Facts {
            version: version.as_deref(),
            model: model.as_deref(),
            effort,
            limits: &limits,
            session: session_text.as_deref(),
            folder: bar::folder_name(session.working_dir.as_deref().or(session.repo_root.as_deref())),
            git: git.as_deref(),
            context: context.as_ref().map(|(text, _)| text.as_str()),
        };
        let content = (self.content_width() - 24.).max(0.);
        let em = f32::from(crate::system::fs(super::composer_context::FONT_SIZE));
        let row_height = ROW_HEIGHT.max(em * 1.6);
        let cell = em * 0.6;
        let rows = bar::fit(bar::build(&facts), content, cell);
        let ink = super::session_facts::Ink::new(t, None);
        // Amber and red must stay readable on a light background. The theme
        // warning colour is tuned for the dark theme only.
        let light = t.background.l >= 0.5;
        let amber: gpui::Hsla = if light { gpui::rgb(0xb45309).into() } else { t.warning };
        let red: gpui::Hsla = if light { gpui::rgb(0xb42332).into() } else { t.error };
        let tone = |tone: Tone| match tone {
            Tone::Plain => t.text_secondary,
            Tone::Model => ink.model,
            Tone::Amber => amber,
            Tone::Red => red,
        };
        let busy = session.is_processing;
        let mut column = div()
            .id("bottom-bar")
            .debug_selector(|| "bottom-bar".into())
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .w_full();
        // The question takes the two rows the bar already has, so the chat
        // never moves while it is open.
        if self.bar_confirm {
            return column
                .child(self.render_compact_question(busy, row_height, t, cx))
                .into_any_element();
        }
        let mut nth = 0usize;
        for (row_index, row) in rows.into_iter().enumerate() {
            if row.cells.is_empty() {
                continue;
            }
            // Row 1 keeps its 22 point text band at the bottom of a taller
            // touch box and row 2 at the top, so the two touch boxes meet at
            // the row edge and never overlap. Neither costs layout height:
            // the extra part is a negative margin on the row, and each cell
            // pads its own text back into the 22 point band.
            let mut line = div()
                .flex()
                .items_center()
                .min_w_0()
                .w_full()
                .h(px(row_height + HIT_PAD))
                .when(row_index == 0, |d| d.mt(px(-HIT_PAD)))
                .when(row_index > 0, |d| d.mb(px(-HIT_PAD)))
                .gap(px(CELL_GAP))
                .whitespace_nowrap();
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
                    .when(row_index == 0, |d| d.pt(px(HIT_PAD)))
                    .when(row_index > 0, |d| d.pb(px(HIT_PAD)))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .when(dim, |d| d.opacity(0.55))
                    .child(
                        label(cell.text, color, super::composer_context::FONT_SIZE)
                            .min_w_0()
                            .truncate(),
                    );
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
        column.into_any_element()
    }

    /// The compaction question in the two rows the bar already has: the
    /// question on row 1 and the two answers on row 2. Nothing moves.
    fn render_compact_question(
        &self,
        busy: bool,
        row_height: f32,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let button = |id: &'static str, text: &'static str, strong: bool, t: &Theme| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .a11y_button(text)
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .ink_border(8., if strong { t.border_focus } else { t.text_muted })
                .cursor_pointer()
                .child(label(text, if strong { t.text_strong } else { t.text_secondary }, 12.))
        };
        div()
            .id("bar-compact-confirm")
            .debug_selector(|| "bar-compact-confirm".into())
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .w_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .w_full()
                    .h(px(row_height + HIT_PAD))
                    .mt(px(-HIT_PAD))
                    .pt(px(HIT_PAD))
                    .child(
                        label(
                            if busy {
                                "A turn is running. Compact when it ends?"
                            } else {
                                "Compact this session?"
                            },
                            t.text_strong,
                            12.,
                        )
                        .min_w_0()
                        .truncate()
                        .w_full(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(CELL_GAP))
                    .min_w_0()
                    .w_full()
                    .h(px(row_height + HIT_PAD))
                    .mb(px(-HIT_PAD))
                    .pb(px(HIT_PAD))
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
                // Copy the full server session name: `jcode --resume` accepts
                // it. The bar shows only the short label.
                let name = self
                    .session
                    .session_id
                    .as_deref()
                    .and_then(bar::session_copy_name)
                    .map(str::to_owned);
                match name {
                    Some(name) => {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(name));
                        haptics::play(Haptic::Success);
                        self.toast("Full session name copied");
                    }
                    None => self.toast("No session name yet"),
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
