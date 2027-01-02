//! Text model of the persistent bottom bar: two compact rows in the style of
//! the terminal footer, always visible above the keyboard.
//!
//! Row 1 names the server version, the model, the effort and the account
//! limits. Row 2 names the session, the folder, the Git state and the context
//! use. Presentation only, so the visible text and the fitting rules are
//! testable without a window.

/// Used share at which a limit or the context turns amber, then red.
pub const AMBER: u8 = 75;
pub const RED: u8 = 90;
/// Extra touch height that costs no layout: row 1 reaches up into the gap
/// under the editor, row 2 down toward the screen edge.
pub const HIT_PAD: f32 = 6.;
/// A session title keeps this many characters before it hides.
pub const MIN_TITLE_CHARS: usize = 6;
/// Space between two cells of one row.
pub const CELL_GAP: f32 = 8.;

/// What a tap on a bar cell does. A cell without one is read-only text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open the model sheet.
    Model,
    /// Ask the server for the usage report.
    Usage,
    /// Open the folder sheet.
    Folder,
    /// Ask for the compact confirmation.
    Compact,
    /// Copy the full session name.
    CopySession,
    /// Open the Git changes sheet.
    Git,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    /// The model keeps the pink of the old composer line.
    Model,
    Amber,
    Red,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub id: &'static str,
    pub text: String,
    pub action: Option<Action>,
    pub tone: Tone,
    /// Shorter cells drop first when the row is too narrow. Zero never drops,
    /// so the limits and the context stay whole.
    pub shorten: u8,
    /// True for the one cell that gives way first: the session title shrinks
    /// with an ellipsis before any other cell drops.
    pub flex: bool,
}

impl Cell {
    fn text(id: &'static str, text: impl Into<String>, action: Option<Action>, shorten: u8) -> Self {
        Self { id, text: text.into(), action, tone: Tone::Plain, shorten, flex: false }
    }

    fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    fn flex(mut self) -> Self {
        self.flex = true;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub cells: Vec<Cell>,
}

/// The facts one bar frame shows. A `None` value is hidden, never invented.
pub struct Facts<'a> {
    /// Version the server reported on its last `/health` reply.
    pub version: Option<&'a str>,
    /// Model name as the composer shows it, such as `Opus 5.6`.
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    /// Account limits as the panel names them, with the share already used.
    pub limits: &'a [(String, u8)],
    /// The session title the drawer shows, else its short name.
    pub session: Option<&'a str>,
    pub folder: Option<&'a str>,
    pub git: Option<&'a str>,
    pub context: Option<&'a str>,
}

/// Severity of a used share: amber from 75%, red from 90%.
pub fn share_tone(used: u8) -> Tone {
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
pub fn session_label(id: &str) -> String {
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

/// The text a tap on the session cell copies: the full session name that
/// `jcode --resume` accepts, for example
/// `session_owl_1798877996916_75f573cb3dc76dda`. A session id can carry a host
/// or tenant prefix before `::`, so only the real session name comes out. No
/// id means no copy.
pub fn session_copy_name(id: &str) -> Option<&str> {
    let mut fallback = None;
    for part in id.split("::").map(str::trim).filter(|part| !part.is_empty()) {
        if part.starts_with("session_") {
            return Some(part);
        }
        fallback = Some(part);
    }
    fallback
}

/// `ctx 4%` when the budget is known, else `ctx 13k`. An unknown use hides it.
pub fn context_cell(used: Option<u64>, budget: Option<u64>) -> Option<(String, Tone)> {
    let used = used.filter(|&used| used > 0)?;
    match budget.filter(|&budget| budget > 0) {
        Some(budget) => {
            let pct = (u128::from(used) * 100 / u128::from(budget)).min(100) as u8;
            Some((format!("ctx {pct}%"), share_tone(pct)))
        }
        None if used >= 1_000 => Some((format!("ctx {}k", (used + 500) / 1_000), Tone::Plain)),
        None => Some((format!("ctx {used}"), Tone::Plain)),
    }
}

/// The folder name of a working directory, never a full path.
pub fn folder_name(working_dir: Option<&str>) -> Option<&str> {
    let path = working_dir?.trim().trim_end_matches('/');
    let name = path.rsplit('/').next().unwrap_or(path);
    (!name.is_empty()).then_some(name)
}

pub fn build(facts: &Facts<'_>) -> [Row; 2] {
    let mut top = Vec::new();
    if let Some(version) = facts.version.filter(|v| !v.trim().is_empty()) {
        top.push(Cell::text("bar-version", version.trim(), None, 1));
    }
    if let Some(model) = facts.model.filter(|m| !m.trim().is_empty()) {
        top.push(Cell::text("bar-model", model.trim(), Some(Action::Model), 2).tone(Tone::Model));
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
        bottom.push(Cell::text("bar-session", session.trim(), Some(Action::CopySession), 0).flex());
    }
    if let Some(folder) = facts.folder.filter(|f| !f.trim().is_empty()) {
        bottom.push(Cell::text("bar-folder", folder.trim(), Some(Action::Folder), 1));
    }
    if let Some(git) = facts.git.filter(|g| !g.trim().is_empty()) {
        bottom.push(Cell::text("bar-git", git.trim(), Some(Action::Git), 0));
    }
    if let Some(context) = facts.context.filter(|c| !c.trim().is_empty()) {
        bottom.push(Cell::text("bar-context", context.trim(), Some(Action::Compact), 0));
    }
    [Row { cells: top }, Row { cells: bottom }]
}

pub fn cell_width(text: &str, cell: f32) -> f32 {
    (text.chars().count() as f32 * cell).ceil()
}

/// Cut `text` to `chars` characters, the last one being an ellipsis.
pub fn ellipsize(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        return text.to_string();
    }
    if chars <= 1 {
        return "…".to_string();
    }
    let mut out: String = text.chars().take(chars - 1).collect();
    out.push('…');
    out
}

fn row_width(cells: &[Cell], cell: f32) -> f32 {
    cells.iter().map(|c| cell_width(&c.text, cell)).sum::<f32>()
        + CELL_GAP * cells.len().saturating_sub(1) as f32
}

/// The limits and the context stay whole. The Git state stays too. The one
/// flex cell, the session title, shrinks with an ellipsis down to a readable
/// length and then hides. The folder drops only after the title is gone, and
/// the short cells of row 1 drop first to last.
pub fn fit(rows: [Row; 2], available: f32, cell: f32) -> [Row; 2] {
    let shrink = |mut cells: Vec<Cell>| -> Vec<Cell> {
        while row_width(&cells, cell) > available {
            if let Some(index) = cells.iter().position(|c| c.flex) {
                let gaps = CELL_GAP * cells.len().saturating_sub(1) as f32;
                let fixed: f32 = cells
                    .iter()
                    .filter(|c| !c.flex)
                    .map(|c| cell_width(&c.text, cell))
                    .sum::<f32>()
                    + gaps;
                let chars = ((available - fixed).max(0.) / cell).floor() as usize;
                let text = ellipsize(&cells[index].text, chars);
                if chars >= MIN_TITLE_CHARS && text != cells[index].text {
                    cells[index].text = text;
                    continue;
                }
                cells.remove(index);
                continue;
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(row: &Row) -> Vec<&str> {
        row.cells.iter().map(|c| c.text.as_str()).collect()
    }

    fn facts<'a>(limits: &'a [(String, u8)]) -> Facts<'a> {
        Facts {
            version: Some("v1.12.2-dev"),
            model: Some("Opus 5.6"),
            effort: Some("low"),
            limits,
            session: Some("Move4 delayed append"),
            folder: Some("jcode-mobile"),
            git: Some("master +1 ~1 ?1 ↑2 ↓1"),
            context: Some("ctx 4%"),
        }
    }

    fn limits() -> Vec<(String, u8)> {
        vec![("5h".to_string(), 13u8), ("7d".to_string(), 77u8)]
    }

    #[test]
    fn bar_rows_show_the_live_facts_in_order() {
        let limits = limits();
        let [top, bottom] = build(&facts(&limits));
        assert_eq!(texts(&top), ["v1.12.2-dev", "Opus 5.6", "low", "5h 13%", "7d 77%"]);
        assert_eq!(
            texts(&bottom),
            ["Move4 delayed append", "jcode-mobile", "master +1 ~1 ?1 ↑2 ↓1", "ctx 4%"]
        );
        assert_eq!(top.cells[1].tone, Tone::Model);
        assert_eq!(top.cells[1].action, Some(Action::Model));
        assert_eq!(top.cells[2].action, Some(Action::Model));
        assert_eq!(top.cells[3].tone, Tone::Plain);
        assert_eq!(top.cells[4].tone, Tone::Amber, "77% used is amber");
        assert_eq!(top.cells[3].action, Some(Action::Usage));
        assert_eq!(bottom.cells[0].action, Some(Action::CopySession));
        assert!(bottom.cells[0].flex, "the session title is the only flex cell");
        assert_eq!(bottom.cells[1].action, Some(Action::Folder));
        assert_eq!(bottom.cells[2].action, Some(Action::Git));
        assert_eq!(bottom.cells[3].action, Some(Action::Compact));
    }

    #[test]
    fn bar_missing_facts_are_hidden_and_colour_follows_the_used_share() {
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
    fn bar_row_one_drops_the_short_cells_before_the_limits() {
        let limits = limits();
        let rows = build(&facts(&limits));
        // Room for the limits only: the version, the model and the effort drop.
        let [top, bottom] = fit(rows, 20., 6.3);
        assert_eq!(texts(&top), ["5h 13%", "7d 77%"]);
        // The context and the Git state stay whole on row 2, which keeps the
        // shortest of the three fixed cells: the folder drops, not Git.
        assert_eq!(texts(&bottom), ["master +1 ~1 ?1 ↑2 ↓1", "ctx 4%"]);
        // A generous width keeps every cell.
        let rows = build(&facts(&limits));
        let [top, bottom] = fit(rows, 1000., 6.3);
        assert_eq!(texts(&top).len(), 5);
        assert_eq!(texts(&bottom).len(), 4);
    }

    #[test]
    fn bar_row_two_keeps_git_and_ctx_and_cuts_the_title() {
        // A phone row: 345 points of content and 10.5 point text at 0.6em.
        let cell = 6.3;
        let limits = limits();
        let mut facts = facts(&limits);
        facts.model = None;
        facts.effort = None;
        facts.version = None;
        facts.git = Some("master ~1 ?2");
        facts.context = Some("ctx 1%");
        facts.session = Some("Name the shape and the room around it");
        facts.folder = Some("cut-test");
        let rows = build(&facts);
        let [_, bottom] = fit(rows, 345., cell);
        let shown = texts(&bottom);
        assert_eq!(shown.len(), 4, "no cell drops at a phone width: {shown:?}");
        assert!(shown[0].ends_with('…') && shown[0].len() > MIN_TITLE_CHARS, "{shown:?}");
        assert_eq!(shown[1], "cut-test");
        assert_eq!(shown[2], "master ~1 ?2", "the Git state stays whole");
        assert_eq!(shown[3], "ctx 1%", "the context stays whole");
        // The same width before a turn had shorter Git text and more title.
        let mut calm = facts;
        calm.git = Some("master");
        calm.context = Some("ctx 1%");
        let [_, bottom] = fit(build(&calm), 345., cell);
        let calm_title = texts(&bottom)[0].chars().count();
        assert!(calm_title > shown[0].chars().count(), "a longer Git text costs title only");
    }

    #[test]
    fn bar_title_hides_before_git_and_ctx() {
        let limits = limits();
        let mut facts = facts(&limits);
        facts.session = Some("A very long session title that will not fit anywhere");
        facts.git = Some("master ~1 ?2");
        facts.context = Some("ctx 1%");
        facts.folder = Some("cut-test");
        // Git + folder + ctx + gaps need 189 points at this cell width.
        let [_, bottom] = fit(build(&facts), 150., 6.3);
        assert_eq!(texts(&bottom), ["master ~1 ?2", "ctx 1%"], "the title and the folder go");
        // Just enough for a short title: six characters, the last an ellipsis.
        let [_, bottom] = fit(build(&facts), 230., 6.3);
        assert_eq!(texts(&bottom), ["A ver…", "cut-test", "master ~1 ?2", "ctx 1%"]);
        // Three characters of title are not a readable title.
        let [_, bottom] = fit(build(&facts), 210., 6.3);
        assert_eq!(texts(&bottom), ["cut-test", "master ~1 ?2", "ctx 1%"]);
    }

    #[test]
    fn bar_context_cell_reads_a_share_or_a_short_count() {
        assert_eq!(context_cell(Some(42_000), Some(1_000_000)), Some(("ctx 4%".into(), Tone::Plain)));
        assert_eq!(context_cell(Some(800_000), Some(1_000_000)), Some(("ctx 80%".into(), Tone::Amber)));
        assert_eq!(context_cell(Some(950_000), Some(1_000_000)), Some(("ctx 95%".into(), Tone::Red)));
        // A history reply has the prompt tokens but no budget.
        assert_eq!(context_cell(Some(12_726), None), Some(("ctx 13k".into(), Tone::Plain)));
        assert_eq!(context_cell(Some(800), None), Some(("ctx 800".into(), Tone::Plain)));
        assert_eq!(context_cell(None, Some(1_000_000)), None);
        assert_eq!(context_cell(Some(0), Some(1_000_000)), None);
    }

    #[test]
    fn bar_folders_read_as_their_last_name_only() {
        assert_eq!(folder_name(Some("/home/demo/jcode-mobile/")), Some("jcode-mobile"));
        assert_eq!(folder_name(Some("/repo")), Some("repo"));
        assert_eq!(folder_name(Some("/")), None);
        assert_eq!(folder_name(None), None);
    }

    #[test]
    fn bar_session_names_stay_short_and_distinct() {
        assert_eq!(session_label("session_hibiscus_1798824002739_abc"), "Hibiscus");
        assert_eq!(session_label("session_mouse_1_2"), "Mouse");
        assert_eq!(session_label("plain-id-1234"), "plain-id");
        assert_eq!(session_label("session__1_2"), "session_");
    }

    #[test]
    fn bar_copy_keeps_the_full_session_name() {
        let id = "session_owl_1798877996916_75f573cb3dc76dda";
        assert_eq!(session_copy_name(id), Some(id));
        assert_eq!(session_copy_name(&format!("kareem-laptop::{id}")), Some(id));
        assert_eq!(session_copy_name("plain-id-1234"), Some("plain-id-1234"));
        assert_eq!(session_copy_name(""), None);
        assert_eq!(session_copy_name("  "), None);
        let short = session_label(id);
        assert_eq!(short, "Owl", "the bar still shows the short label");
        assert_ne!(session_copy_name(id), Some(short.as_str()));
    }

    #[test]
    fn bar_ellipsis_keeps_the_ends_honest() {
        assert_eq!(ellipsize("abcdef", 6), "abcdef");
        assert_eq!(ellipsize("abcdefg", 6), "abcde…");
        assert_eq!(ellipsize("abcdefg", 2), "a…");
        assert_eq!(ellipsize("abcdefg", 0), "…");
    }
}
