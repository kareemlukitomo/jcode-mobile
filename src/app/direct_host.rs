//! Android sign-in alternative. State, messages and device tickets are kept
//! separate from the Cloud account, sync service and persisted tab collection.
use super::*;
use jcode_mobile_core::direct_gateway::{self as gateway, Event, Ticket};

pub(super) struct Panel {
    url: Entity<TextInput>,
    code: Entity<TextInput>,
    session: Entity<TextInput>,
    directory: Entity<TextInput>,
    draft: Entity<TextInput>,
    ticket: Option<Ticket>,
    commands: Option<tokio::sync::mpsc::Sender<String>>,
    pump: Option<gpui::Task<()>>,
    status: String,
    ready: bool,
    busy: bool,
    text: String,
    scroll: ScrollHandle,
}

impl Panel {
    pub(super) fn new(cx: &mut Context<MobileApp>) -> Self {
        let draft = cx.new(|cx| {
            let mut input = TextInput::new("Message your agent…", cx);
            input.max_lines = 4;
            input
        });
        Self {
            url: cx.new(|cx| TextInput::new("https://jcode.example.org", cx)),
            code: cx.new(|cx| {
                let mut input = TextInput::new("One-time pairing code", cx);
                input.secure = true;
                input
            }),
            session: cx.new(|cx| TextInput::new("Existing session ID", cx)),
            directory: cx.new(|cx| TextInput::new("/workspace/repo", cx)),
            draft,
            ticket: None, commands: None, pump: None, ready: false, busy: false,
            status: "Run jcode pair on your server. The device token lasts here until you leave this view.".into(),
            text: String::new(), scroll: ScrollHandle::new(),
        }
    }

    pub(super) fn focused(&self, window: &Window, cx: &App) -> Option<Entity<TextInput>> {
        [&self.url, &self.code, &self.session, &self.directory, &self.draft]
            .into_iter().find(|i| i.read(cx).is_focused(window)).cloned()
    }

    fn apply(&mut self, event: Event, cx: &mut Context<MobileApp>) {
        match event {
            Event::Paired(ticket) => {
                self.ticket = Some(ticket);
                self.status = "Opening the session…".into();
            }
            Event::History(id, text) => {
                self.session.update(cx, |input, cx| input.set_text(id, cx));
                self.text = text;
                self.ready = true;
                self.busy = false;
                self.status = "Connected".into();
            }
            Event::Delta(text) => self.text.push_str(&text),
            Event::Tool(tool) => self.status = format!("Running {tool}"),
            Event::Complete => {
                self.busy = false;
                self.status = "Connected".into();
                self.text.push_str("\n\n");
            }
            Event::Failed(message) => {
                self.commands = None;
                self.ready = false;
                self.busy = false;
                self.status = message.into();
            }
        }
        // Bound the rendered plain-text preview even for very large histories.
        if self.text.len() > 48_000 {
            let mut from = self.text.len() - 40_000;
            while !self.text.is_char_boundary(from) { from += 1; }
            self.text.replace_range(..from, "…\n");
        }
        self.scroll.scroll_to_bottom();
    }
}

impl MobileApp {
    fn start_direct(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.direct.as_mut() else { return };
        if panel.commands.is_some() || self.offline { return; }
        let server = panel.url.read(cx).text().trim().to_owned();
        let code = panel.code.read(cx).text().trim().to_owned();
        let session = panel.session.read(cx).text().trim().to_owned();
        let dir = panel.directory.read(cx).text().trim().to_owned();
        if !session.is_empty() && !dir.is_empty() && panel.ticket.is_none() {
            panel.status = "Choose either a session ID or a directory.".into();
            cx.notify();
            return;
        }
        let link = match gateway::open(&server, code, panel.ticket.clone(), session, dir) {
            Ok(link) => link,
            Err(reason) => { panel.status = reason.into(); cx.notify(); return; }
        };
        panel.code.update(cx, |i, cx| i.set_text("", cx));
        panel.status = "Connecting…".into();
        panel.commands = Some(link.send);
        let mut events = link.events;
        // Dropping this task on disconnect retires the event stream. A new view
        // cannot receive a previous host's history or pending reply.
        panel.pump = Some(cx.spawn(async move |this, cx| {
            while let Some(first) = events.next().await {
                let mut batch = vec![first];
                while batch.len() < 64 {
                    let Ok(event) = events.try_recv() else { break };
                    batch.push(event);
                }
                let stop = batch.iter().any(|ev| matches!(ev, Event::Failed(_)));
                if this.update(cx, |this, cx| {
                    if let Some(panel) = this.direct.as_mut() {
                        for event in batch { panel.apply(event, cx); }
                        cx.notify();
                    }
                }).is_err() || stop { break; }
            }
        }));
        cx.notify();
    }

    fn direct_send(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.direct.as_mut() else { return };
        if !panel.ready || panel.busy { return; }
        let text = panel.draft.read(cx).text().trim().to_owned();
        if text.is_empty() { return; }
        let Some(tx) = &panel.commands else { return };
        if tx.try_send(text.clone()).is_err() {
            panel.status = "Unable to queue message. Your draft is still here.".into();
        } else {
            panel.busy = true;
            panel.status = "Waiting for the agent…".into();
            panel.text.push_str(&format!("You\n{text}\n\nJCode\n"));
            panel.draft.update(cx, |input, cx| input.set_text("", cx));
            panel.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    pub(super) fn render_direct_host(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let panel = self.direct.as_ref().expect("direct panel");
        let paired = panel.ticket.is_some();
        let active = panel.commands.is_some();
        let banner = label(panel.status.clone(), if panel.ready { t.ok } else { t.text_secondary }, 13.)
            .whitespace_normal().w_full().line_height(crate::system::fs(19.));
        let root = div().size_full().min_h_0().flex().flex_col().gap(px(10.)).px(px(18.)).py(px(10.))
            .child(div().flex().items_center().justify_between().w_full()
                .child(label("Self-hosted", t.text_strong, 20.))
                .child(div().w(px(124.)).child(
                    outline_button("leave-direct", if paired || active { "Disconnect" } else { "Back" }, true, t)
                        .on_click(cx.listener(|this, _, window, cx| {
                            window.blur(cx);
                            window.dismiss_virtual_keyboard();
                            this.direct = None;
                            cx.notify();
                        })))));
        if !paired && !active {
            return root.child(div().id("direct-fields").flex_1().min_h_0().overflow_y_scroll()
                .child(div().w_full().flex().flex_col().gap(px(12.))
                    .child(label("Gateway URL", t.text_muted, 13.)).child(panel.url.clone())
                    .child(panel.code.clone())
                    .child(label("Resume by ID", t.text_muted, 13.)).child(panel.session.clone())
                    .child(label("Or start in a server directory", t.text_muted, 13.))
                    .child(panel.directory.clone())
                    .child(banner)
                    .child(outline_button("direct-connect", "Pair and connect", true, t)
                        .on_click(cx.listener(|this, _, window, cx| {
                            window.blur(cx);
                            window.dismiss_virtual_keyboard();
                            this.start_direct(cx);
                        }))))).into_any_element();
        }
        let send_ok = panel.ready && !panel.busy;
        let preview = if panel.text.is_empty() { "No messages yet.".to_string() } else { panel.text.clone() };
        root.child(label(panel.url.read(cx).text().to_string(), t.text_secondary, 12.).truncate())
            .child(label(panel.session.read(cx).text().to_string(), t.text_muted, 12.).truncate())
            .child(div().id("direct-history").flex_1().min_h_0().overflow_y_scroll().track_scroll(&panel.scroll)
                .child(label(preview, t.text, 14.).whitespace_normal().w_full().line_height(crate::system::fs(21.))))
            .child(banner)
            .when(paired && !active, |d| d.child(outline_button("direct-retry", "Reconnect", true, t)
                .on_click(cx.listener(|this, _, _, cx| this.start_direct(cx)))))
            .when(paired, |d| d.child(panel.draft.clone())
                .child(outline_button("direct-send", if panel.busy { "Working…" } else { "Send" }, send_ok, t)
                    .when(send_ok, |b| b.on_click(cx.listener(|this, _, _, cx| this.direct_send(cx))))))
            .into_any_element()
    }
}
