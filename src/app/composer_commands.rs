//! Slash commands typed in the composer.
//!
//! A known command runs in the app or as a gateway runtime command. Any other
//! text that starts with a slash goes to the agent as a normal prompt.
use super::*;
use jcode_mobile_core::jcode_sdk::RuntimeCommand;

/// Name and one-line summary of every command the app knows.
pub(in crate::app) const COMMANDS: [(&str, &str); 8] = [
    ("compact", "Compact the conversation"),
    ("clear", "Clear this conversation"),
    ("model", "Choose a model"),
    ("usage", "Show account usage"),
    ("context", "Show context use"),
    ("skills", "List the server skills"),
    ("memory", "Show server memory"),
    ("help", "List these commands"),
];

/// Effort values the gateway accepts, as the model sheet offers them.
const EFFORTS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

pub(super) enum SlashOutcome {
    /// Ordinary text. Send it as a prompt.
    NotACommand,
    /// The command ran. Clear the composer.
    Ran,
    /// The command replaced the composer text. Keep it and show the picker.
    Fill(String),
}

/// The text after the slash while the editor holds a bare command word.
fn query_of(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('/')?;
    if rest.len() > 24 || rest.contains(char::is_whitespace) {
        return None;
    }
    Some(rest)
}

/// Commands that match a partial word, in their listed order.
fn suggestions(query: &str) -> Vec<(&'static str, &'static str)> {
    let query = query.to_ascii_lowercase();
    COMMANDS
        .iter()
        .filter(|(name, _)| name.starts_with(&query))
        .map(|(name, detail)| (*name, *detail))
        .collect()
}

impl MobileApp {
    fn runtime_command(&mut self, command: RuntimeCommand) -> SlashOutcome {
        self.send(|id| Request::RuntimeCommand { id, command });
        SlashOutcome::Ran
    }

    /// Run a slash command. Unknown names return `NotACommand` so the prompt
    /// still reaches the agent.
    pub(super) fn run_slash_command(
        &mut self,
        text: &str,
        cx: &mut Context<Self>,
    ) -> SlashOutcome {
        let Some(rest) = text.trim().strip_prefix('/') else {
            return SlashOutcome::NotACommand;
        };
        let mut parts = rest.split_whitespace();
        let name = parts.next().unwrap_or("").to_ascii_lowercase();
        let argument = parts.next().unwrap_or("").to_owned();
        match name.as_str() {
            "compact" => {
                haptics::play(Haptic::Selection);
                self.send(|id| Request::Compact { id });
                SlashOutcome::Ran
            }
            "clear" => {
                haptics::play(Haptic::Selection);
                self.send(|id| Request::Clear { id });
                SlashOutcome::Ran
            }
            "model" => {
                haptics::play(Haptic::Light);
                // `/model deepseek` opens the sheet with the filter filled.
                self.open_model_picker((!argument.is_empty()).then_some(argument.as_str()), cx);
                SlashOutcome::Ran
            }
            "effort" => {
                let effort = argument.to_ascii_lowercase();
                if EFFORTS.contains(&effort.as_str()) && self.effort_offered(&effort) {
                    haptics::play(Haptic::Selection);
                    let value = effort.clone();
                    self.send(|id| Request::SetReasoningEffort { id, effort });
                    self.session.reasoning_effort = Some(value);
                    SlashOutcome::Ran
                } else {
                    haptics::play(Haptic::Light);
                    self.open_model_picker(None, cx);
                    SlashOutcome::Ran
                }
            }
            "usage" => {
                // The report shows in the transcript once the server answers.
                self.session.usage_notice_wanted = true;
                self.send(|id| Request::AccountUsage { id });
                SlashOutcome::Ran
            }
            "context" => {
                // The device answers at once from its last measurement. The
                // server's counts replace the same notice when they arrive.
                self.session.begin_context_report();
                self.runtime_command(RuntimeCommand::Context)
            }
            "skills" => self.runtime_command(RuntimeCommand::Skills),
            "memory" => self.runtime_command(RuntimeCommand::Memory),
            "help" => SlashOutcome::Fill("/".into()),
            _ => SlashOutcome::NotACommand,
        }
    }

    /// Complete a command from the editor.
    fn complete_slash(&mut self, command: &str, cx: &mut Context<Self>) -> SlashOutcome {
        let outcome = self.run_slash_command(command, cx);
        match &outcome {
            SlashOutcome::Fill(text) => {
                let text = text.clone();
                self.composer.update(cx, |t, cx| t.set_text(&text, cx));
            }
            _ => {
                self.composer.update(cx, |t, cx| t.set_text("", cx));
            }
        }
        outcome
    }

    /// The command list shown while the editor holds a slash query.
    pub(super) fn render_slash_picker(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let text = self.composer.read(cx).text().to_owned();
        let Some(query) = query_of(&text) else {
            return div().into_any_element();
        };
        let rows = suggestions(query);
        if rows.is_empty() {
            return div().into_any_element();
        }
        let mut list = div()
            .id("slash-commands")
            .debug_selector(|| "slash-commands".into())
            .flex()
            .flex_col()
            .gap(px(2.))
            .pb(px(6.));
        for (name, detail) in rows {
            let command = format!("/{name}");
            let pressed = command.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("slash-{name}")))
                    .debug_selector(move || format!("slash-{name}"))
                    .a11y_button(format!("{command}. {detail}"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .h(px(36.))
                    .px(px(10.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .active(|row| row.opacity(0.85))
                    .child(label(command, t.text_strong, 13.))
                    .child(label(detail.to_string(), t.text_secondary, 11.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        haptics::play(Haptic::Selection);
                        this.complete_slash(&pressed, cx);
                        cx.notify();
                    })),
            );
        }
        list.into_any_element()
    }
}
