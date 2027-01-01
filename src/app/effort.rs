//! Reasoning effort chips in the model sheet.
//!
//! The harness API carries `SetReasoningEffort`. A provider that does not
//! support a value answers with an error, which the transcript banner shows.
use super::*;

const EFFORTS: [(&str, &str, &str); 6] = [
    ("effort-minimal", "minimal", "Minimal"),
    ("effort-low", "low", "Low"),
    ("effort-medium", "medium", "Medium"),
    ("effort-high", "high", "High"),
    ("effort-xhigh", "xhigh", "XHigh"),
    ("effort-max", "max", "Max"),
];

impl MobileApp {
    /// Claude has no `minimal` effort: the server rejects it.
    fn claude_route(&self) -> bool {
        self.session
            .provider_name
            .as_deref()
            .into_iter()
            .chain(self.session.serving_route.as_ref().and_then(|r| r.provider))
            .any(|name| crate::labels::pretty_provider(name) == "Anthropic")
    }

    /// Whether the attached provider accepts this effort value.
    pub(super) fn effort_offered(&self, value: &str) -> bool {
        value != "minimal" || !self.claude_route()
    }

    /// Effort chips for the attached model. Hidden until a session exists.
    pub(super) fn render_effort_row(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.session.session_id.is_none() || self.session.model_name.is_none() {
            return div().into_any_element();
        }
        let current = self
            .session
            .reasoning_effort
            .clone()
            .or_else(|| self.session.serving_route.as_ref().and_then(|r| r.reasoning_effort.clone()));
        let mut row = div().flex().flex_wrap().gap(px(6.)).px(px(16.)).pb(px(8.));
        for (id, value, name) in EFFORTS {
            if !self.effort_offered(value) {
                continue;
            }
            let selected = current.as_deref() == Some(value);
            row = row.child(
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .a11y_button(name)
                    .flex_none()
                    .h(px(32.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .ink_border(999., if selected { t.border_focus } else { t.text_muted })
                    .when(selected, |chip| chip.bg(t.selection))
                    .cursor_pointer()
                    .active(|chip| chip.opacity(0.85))
                    .child(label(name, if selected { t.text_strong } else { t.text_secondary }, 12.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        crate::haptics::play(Haptic::Selection);
                        let effort = value.to_string();
                        this.send(|id| Request::SetReasoningEffort { id, effort });
                        this.session.reasoning_effort = Some(value.to_string());
                        cx.notify();
                    })),
            );
        }
        row.into_any_element()
    }
}
