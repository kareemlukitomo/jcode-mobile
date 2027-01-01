//! Self-hosted mode. A paired JCode server is a first-class backend beside a
//! cloud account: after pairing, the normal chat interface opens and every
//! feature that needs Jcode servers stays hidden.
use super::*;

/// Sign-in form for a self-hosted server. The one-time code is not persisted.
pub(super) struct PairForm {
    pub(super) address: Entity<TextInput>,
    pub(super) code: Entity<TextInput>,
    pub(super) status: String,
    pub(super) busy: bool,
}

impl PairForm {
    pub(super) fn new(cx: &mut Context<MobileApp>) -> Self {
        Self {
            address: cx.new(|cx| TextInput::new("https://jcode.example.org", cx)),
            code: cx.new(|cx| {
                let mut input = TextInput::new("One-time pairing code", cx);
                input.secure = true;
                input
            }),
            status: "Enter the HTTPS address of your JCode server and a one-time pairing code, or read the QR code that jcode-pair prints.".into(),
            busy: false,
        }
    }

    pub(super) fn focused(&self, window: &Window, cx: &App) -> Option<Entity<TextInput>> {
        [&self.address, &self.code]
            .into_iter()
            .find(|input| input.read(cx).is_focused(window))
            .cloned()
    }
}

/// Folder sheet state for a paired server. One listing is shown at a time,
/// and a late answer for an older request never replaces a newer one.
#[derive(Default)]
pub(super) struct Browse {
    /// Absolute folder the server answered for.
    pub(super) path: String,
    pub(super) parent: Option<String>,
    pub(super) entries: Vec<String>,
    pub(super) loading: bool,
    pub(super) error: Option<String>,
    generation: u64,
}

impl MobileApp {
    /// Load the folder sheet listing from the paired server. None asks for
    /// the folder the server starts new sessions in.
    pub(super) fn browse_server_dir(&mut self, dir: Option<String>, cx: &mut Context<Self>) {
        let Some(server) = self.server.clone() else {
            return;
        };
        let asked = dir.map(|d| d.trim().to_string()).filter(|d| !d.is_empty());
        self.server_browse.generation = self.server_browse.generation.wrapping_add(1);
        let generation = self.server_browse.generation;
        self.server_browse.loading = true;
        self.server_browse.error = None;
        let query = asked.clone().unwrap_or_default();
        let task = cx.background_spawn(async move {
            jcode_mobile_core::self_hosted::check_folder(&server, &query)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let asked = asked.unwrap_or_default();
            this.update(cx, |this, cx| {
                if this.server_browse.generation != generation {
                    return;
                }
                use jcode_mobile_core::self_hosted::FolderCheck;
                this.server_browse.loading = false;
                match result {
                    FolderCheck::Checked(listing) => {
                        if let Some(problem) = listing.problem(&asked) {
                            this.server_browse.error = Some(if asked.is_empty() {
                                "The server has no usable default folder. Type a path and tap Go."
                                    .into()
                            } else {
                                problem
                            });
                        } else {
                            this.server_browse.path = listing.path.clone();
                            this.server_browse.parent = listing.parent.clone();
                            this.server_browse.entries = listing.entries.clone();
                            this.dir_input.update(cx, |input, cx| input.set_text(listing.path, cx));
                        }
                    }
                    FolderCheck::Revoked(message) => this.server_browse.error = Some(message),
                    FolderCheck::Unavailable => {
                        this.server_browse.error =
                            Some("This server cannot list folders. Type a path and tap Go.".into())
                    }
                    FolderCheck::Failed(message) => this.server_browse.error = Some(message),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Folder sheet rows for the paired server: the folder in view, its
    /// parent and its subfolders. Each tap asks the server again.
    pub(super) fn render_server_dirs(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let browse = &self.server_browse;
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(error) = browse.error.clone() {
            rows.push(
                label(error, t.text_secondary, 12.)
                    .whitespace_normal()
                    .px(px(12.))
                    .py(px(8.))
                    .into_any_element(),
            );
        }
        if browse.loading && browse.path.is_empty() {
            rows.push(
                label("Reading the server folder…", t.text_muted, 12.)
                    .px(px(12.))
                    .py(px(10.))
                    .into_any_element(),
            );
            return rows;
        }
        let here = browse.path.clone();
        let mut slot = 0;
        if !here.is_empty() {
            // None selects the folder the picker shows; a path would open it.
            rows.push(self.server_dir_row(t, "server-use", slot, "Use this folder".into(), here.clone(), None, cx));
            slot += 1;
        }
        if let Some(parent) = browse.parent.clone() {
            rows.push(self.server_dir_row(t, "server-dir", slot, "..".into(), "Parent folder".into(), Some(parent), cx));
            slot += 1;
        }
        for entry in browse.entries.iter() {
            let target = if here.is_empty() {
                entry.clone()
            } else if here.ends_with('/') {
                format!("{here}{entry}")
            } else {
                format!("{here}/{entry}")
            };
            rows.push(self.server_dir_row(t, "server-dir", slot, entry.clone(), target.clone(), Some(target), cx));
            slot += 1;
        }
        if rows.is_empty() {
            rows.push(
                label("No subfolders here.", t.text_muted, 12.)
                    .px(px(12.))
                    .py(px(10.))
                    .into_any_element(),
            );
        }
        rows
    }

    /// One folder sheet row. A target folder is opened for browsing. None
    /// starts the tab in the folder that is already in view.
    fn server_dir_row(
        &self,
        t: &Theme,
        id: &'static str,
        slot: usize,
        title: String,
        detail: String,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        super::picker_row((id, slot), title, detail, false, true, t)
            .debug_selector(move || format!("{id}-{slot}"))
            .on_click(cx.listener(move |this, _, _, cx| match target.clone() {
                Some(path) => this.browse_server_dir(Some(path), cx),
                None => {
                    let dir = this.server_browse.path.clone();
                    this.change_dir(dir, cx);
                }
            }))
            .into_any_element()
    }

    /// True while the app is paired with a self-hosted server.
    pub(super) fn self_hosted(&self) -> bool {
        self.server.is_some()
    }

    /// A cloud account or a paired server. Cloud features still check
    /// `self.account` directly so they never run in self-hosted mode.
    pub(super) fn signed_in(&self) -> bool {
        self.account.is_some() || self.server.is_some()
    }

    /// The active backend. A stored self-hosted pairing wins, so no request
    /// reaches Jcode servers while the phone shows the server.
    pub(super) fn mode(&self) -> Option<Mode> {
        Mode::resolve(self.account.clone(), self.server.clone())
    }

    /// Exchange the one-time code, store the pairing and open the chat.
    pub(super) fn start_pairing(&mut self, cx: &mut Context<Self>) {
        if self.offline {
            return;
        }
        // A picture still being read belongs to the old attempt.
        self.cancel_qr_pick();
        let Some(form) = self.pairing.as_mut() else {
            return;
        };
        if form.busy {
            return;
        }
        let address = form.address.read(cx).text().trim().to_owned();
        let code = form.code.read(cx).text().trim().to_owned();
        if address.is_empty() || code.is_empty() {
            form.status = "Enter the server address and the one-time pairing code.".into();
            cx.notify();
            return;
        }
        form.busy = true;
        form.status = "Pairing…".into();
        cx.notify();
        let task = cx.background_spawn(async move {
            jcode_mobile_core::self_hosted::pair(&address, &code)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(server) => match jcode_mobile_core::self_hosted::save(&server) {
                        Ok(()) => {
                            haptics::play(Haptic::Success);
                            this.activate_self_hosted(server, cx);
                        }
                        Err(message) => {
                            haptics::play(Haptic::Error);
                            if let Some(form) = this.pairing.as_mut() {
                                form.busy = false;
                                form.status = message;
                            }
                        }
                    },
                    Err(message) => {
                        haptics::play(Haptic::Error);
                        if let Some(form) = this.pairing.as_mut() {
                            form.busy = false;
                            form.status = match jcode_mobile_core::pair_link::refusal_message(&message) {
                                Some(text) => text.to_string(),
                                None => message,
                            };
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Read `GET /health` on every connect: the bar shows the server version,
    /// and the `git` flag says whether this gateway offers `GET /git`.
    pub(super) fn refresh_server_health(&mut self, cx: &mut Context<Self>) {
        let Some(server) = self.server.clone().filter(|_| !self.offline) else { return };
        let generation = self.auth_generation;
        let task = cx.background_spawn(async move { jcode_mobile_core::self_hosted::health(&server) });
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            this.update(cx, |this, cx| {
                if this.auth_generation != generation || !this.self_hosted() {
                    return;
                }
                let Ok(health) = answer else { return };
                let changed = this.server_version.as_deref() != Some(health.version.as_str())
                    || this.server_git != health.git;
                this.server_version = (!health.version.is_empty()).then_some(health.version);
                this.server_git = health.git;
                if changed && this.server_git {
                    this.refresh_git(cx);
                }
                if changed {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Enter self-hosted mode with a paired server, at launch or after pairing.
    pub(super) fn activate_self_hosted(&mut self, server: Server, cx: &mut Context<Self>) {
        self.cancel_qr_pick();
        self.invalidate_auth();
        self.select_reports(None);
        self.discard_account_workspace(cx);
        if !self.offline {
            // A leftover cloud login would let crash and diagnostics uploads
            // reach Jcode servers. Self-hosted mode has no Jcode account.
            self.store.clear();
        }
        self.account = None;
        self.server = Some(server);
        self.pairing = None;
        self.server_browse = Browse::default();
        self.sign_in_error = None;
        self.account_profile_requested = false;
        self.screen = Screen::Chat;
        self.load_tab_history();
        self.open_cloud_connection(None, None, None, true, Workspace::Discover, cx);
        cx.notify();
    }

    /// Forget the pairing on this device and return to the sign-in screen.
    pub(super) fn unpair_self_hosted(&mut self, cx: &mut Context<Self>) {
        if !self.offline {
            let _ = jcode_mobile_core::self_hosted::clear();
            if let Some(server) = &self.server {
                PrefsStore::default_location().forget_local_tabs(server.origin());
            }
        }
        haptics::play(Haptic::Rigid);
        self.invalidate_auth();
        self.discard_account_workspace(cx);
        self.server = None;
        self.pairing = None;
        self.server_browse = Browse::default();
        self.screen = Screen::SignIn;
        cx.notify();
    }

    /// Move a tab to a server folder after the gateway confirms the folder.
    /// A missing, non-folder or unreadable path is rejected before any tab,
    /// connection or session is created. An older gateway without `/dirs`
    /// skips the check and lets the server answer `CreateSession`.
    pub(super) fn change_dir_checked(
        &mut self,
        dir: String,
        workspace: Workspace,
        cx: &mut Context<Self>,
    ) {
        let Some(server) = self.server.clone() else {
            return;
        };
        let reuse_tab = self.session.transcript.is_empty();
        let check = dir.clone();
        let task = cx.background_spawn(async move {
            jcode_mobile_core::self_hosted::check_folder(&server, &check)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let dir = dir.clone();
            this.update(cx, |this, cx| {
                use jcode_mobile_core::self_hosted::FolderCheck;
                let reject = match &result {
                    FolderCheck::Checked(listing) => listing.problem(&dir),
                    FolderCheck::Revoked(message) => Some(message.clone()),
                    FolderCheck::Unavailable | FolderCheck::Failed(_) => None,
                };
                if let Some(message) = reject {
                    haptics::play(Haptic::Error);
                    this.session.error_banner = Some(message.clone());
                    this.toast(&message);
                    cx.notify();
                    return;
                }
                if reuse_tab {
                    this.start_in_dir(Some(dir), workspace, cx);
                } else {
                    this.new_tab_on_workspace(Some(dir), workspace, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Settings block for the paired server: host, default folder and unpair.
    pub(super) fn server_settings(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(server) = &self.server else {
            return div().into_any_element();
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(14.))
            .pb(px(12.))
            .child(label("Self-hosted server", t.text_secondary, 12.))
            .child(
                label(server.host(), t.text_strong, 15.)
                    .id("settings-server-host")
                    .max_w_full()
                    .truncate(),
            )
            .when(!server.working_dir().is_empty(), |panel| {
                panel.child(
                    label(
                        format!("Default folder · {}", server.working_dir()),
                        t.text_secondary,
                        12.,
                    )
                    .max_w_full()
                    .truncate(),
                )
            })
            .child(
                label(
                    "Billing, cloud machines, push, sync and voice need a Jcode Cloud account and are hidden in this mode.",
                    t.text_muted,
                    12.,
                )
                .whitespace_normal(),
            )
            .child(
                outline_button("unpair-server", "Unpair this server", true, t)
                    .text_color(t.error)
                    .a11y_text_button()
                    .on_click(cx.listener(|this, _, _, cx| this.unpair_self_hosted(cx))),
            )
            .into_any_element()
    }

    pub(super) fn render_pairing(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let form = self.pairing.as_ref().expect("pairing form");
        let busy = form.busy;
        let can_pair = !busy && !self.offline;
        let banner = label(form.status.clone(), if busy { t.text_secondary } else { t.text }, 13.)
            .whitespace_normal()
            .w_full()
            .line_height(crate::system::fs(19.));
        div()
            .id("pairing")
            .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                window.blur(cx);
                window.dismiss_virtual_keyboard();
            })
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(18.))
            .py(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .child(label("Self-hosted", t.text_strong, 20.))
                    .child(div().w(px(124.)).child(
                        outline_button("leave-pairing", "Back", true, t).on_click(cx.listener(
                            |this, _, window, cx| {
                                window.blur(cx);
                                window.dismiss_virtual_keyboard();
                                this.cancel_qr_pick();
                                this.pairing = None;
                                cx.notify();
                            },
                        )),
                    )),
            )
            .child(
                div()
                    .id("pairing-fields")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .child(label("Server address", t.text_muted, 13.))
                            .child(form.address.clone())
                            .child(label("One-time pairing code", t.text_muted, 13.))
                            .child(form.code.clone())
                            .when_some(self.pairing_qr_buttons(t, cx), |fields, buttons| {
                                fields.child(buttons)
                            })
                            .child(banner)
                            .child(
                                outline_button(
                                    "pair-server",
                                    if busy { "Pairing…" } else { "Pair and connect" },
                                    can_pair,
                                    t,
                                )
                                .when(can_pair, |button| {
                                    button.on_click(cx.listener(|this, _, window, cx| {
                                        window.blur(cx);
                                        window.dismiss_virtual_keyboard();
                                        this.start_pairing(cx);
                                    }))
                                }),
                            ),
                    ),
            )
            .into_any_element()
    }
}
