//! Pairing by QR code on the pairing screen: the "Scan QR code" and
//! "Load QR image" buttons, the picture decode and the confirmation step.
//!
//! A scanned code never pairs on its own. The screen fills the manual fields
//! with the scanned host and code, shows the host in the banner and waits for
//! the user to tap "Pair and connect". That tap runs the same pairing request
//! and Keystore save as a typed address.

use super::*;
use crate::haptics::{self, Haptic};
use crate::qr_pairing::{self, Event, Reading};
use futures::StreamExt;

/// QR state for the pairing screen. It belongs to the screen, not to a tab.
#[derive(Default)]
pub(super) struct QrState {
    /// Request id of the picture picker or camera this screen opened.
    request: Option<u64>,
}

impl QrState {
    pub(super) fn busy(&self) -> bool {
        self.request.is_some()
    }
}

impl MobileApp {
    /// Listen for picture results. Picture bytes arrive on a native thread and
    /// are read here on a background worker.
    pub(super) fn install_qr_pairing(&mut self, cx: &mut Context<Self>) {
        let mut rx = qr_pairing::install();
        cx.spawn(async move |this, cx| {
            while let Some((request, event)) = rx.next().await {
                if this
                    .update(cx, |this, cx| this.on_qr_event(request, event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Open the camera (`camera` true) or the gallery picker. The camera app
    /// owns camera access, so no permission prompt comes from this tap.
    pub(super) fn start_qr_pick(&mut self, camera: bool, cx: &mut Context<Self>) {
        if self.offline || self.pairing_qr.busy() {
            return;
        }
        if self.pairing.as_ref().is_none_or(|form| form.busy) {
            return;
        }
        let request = qr_pairing::next_request();
        if qr_pairing::pick(request, camera) {
            self.pairing_qr.request = Some(request);
            self.pairing_status(if camera {
                "Take a photo of the QR code…"
            } else {
                "Choose a screenshot of the QR code…"
            });
        } else {
            haptics::play(Haptic::Error);
            self.pairing_status(if camera {
                "Camera unavailable. Check camera access in Android settings."
            } else {
                "Could not open the picture picker."
            });
        }
        cx.notify();
    }

    /// Close a picture picker when the pairing screen goes away.
    pub(super) fn cancel_qr_pick(&mut self) {
        if let Some(request) = self.pairing_qr.request.take() {
            qr_pairing::cancel(request);
        }
    }

    fn pairing_status(&mut self, text: &str) {
        if let Some(form) = self.pairing.as_mut() {
            form.status = text.to_string();
        }
    }

    fn on_qr_event(&mut self, request: u64, event: Event, cx: &mut Context<Self>) {
        if self.pairing_qr.request != Some(request) || self.pairing.is_none() {
            return;
        }
        match event {
            Event::Picture(bytes) => {
                self.pairing_status("Reading the QR code…");
                cx.notify();
                let task = cx.background_spawn(async move { qr_pairing::read_picture(&bytes) });
                cx.spawn(async move |this, cx| {
                    let reading = task.await;
                    this.update(cx, |this, cx| this.apply_qr_reading(request, reading, cx))
                        .ok();
                })
                .detach();
            }
            Event::Cancelled => {
                self.pairing_qr.request = None;
                self.pairing_status("No picture chosen.");
                cx.notify();
            }
            Event::Unavailable(message) => {
                self.pairing_qr.request = None;
                haptics::play(Haptic::Error);
                self.pairing_status(message);
                cx.notify();
            }
        }
    }

    fn apply_qr_reading(&mut self, request: u64, reading: Reading, cx: &mut Context<Self>) {
        if self.pairing_qr.request != Some(request) {
            return;
        }
        self.pairing_qr.request = None;
        let Some((address, code)) = self.pairing_fields() else {
            return;
        };
        match reading {
            Reading::Link(link) => {
                // Show the host and the code in the manual fields, then ask
                // for the tap that sends the pairing request.
                address.update(cx, |input, cx| input.set_text(link.origin(), cx));
                code.update(cx, |input, cx| input.set_text(link.code().to_string(), cx));
                haptics::play(Haptic::Success);
                self.confirm_scanned(&link);
            }
            Reading::Foreign(error) => {
                haptics::play(Haptic::Error);
                self.pairing_status(error.message());
            }
            Reading::NoCode => {
                haptics::play(Haptic::Error);
                self.pairing_status(NO_CODE);
            }
            Reading::Unreadable => {
                haptics::play(Haptic::Error);
                self.pairing_status(UNREADABLE);
            }
        }
        cx.notify();
    }

    /// The two QR buttons beside the manual fields, on Android only.
    pub(super) fn pairing_qr_buttons(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !qr_pairing::available() {
            return None;
        }
        let busy = self.pairing_qr.busy();
        let enabled = !busy && !self.offline;
        let scan = outline_button("pair-scan-qr", if busy { "Scanning…" } else { "Scan QR code" }, enabled, t)
            .when(enabled, |button| {
                button.on_click(cx.listener(|this, _, window, cx| {
                    window.blur(cx);
                    window.dismiss_virtual_keyboard();
                    this.start_qr_pick(true, cx);
                }))
            });
        let load = outline_button("pair-load-qr", "Load QR image", enabled, t).when(enabled, |button| {
            button.on_click(cx.listener(|this, _, window, cx| {
                window.blur(cx);
                window.dismiss_virtual_keyboard();
                this.start_qr_pick(false, cx);
            }))
        });
        Some(
            div()
                .flex()
                .flex_row()
                .gap(px(8.))
                .w_full()
                .child(div().flex_1().min_w_0().child(scan))
                .child(div().flex_1().min_w_0().child(load))
                .into_any_element(),
        )
    }

    /// A `jcode://pair` link from another app. The same confirmation applies:
    /// the address and code are filled in and the user must tap the button.
    pub(super) fn on_pair_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if self.offline {
            return;
        }
        if self.server.is_some() {
            haptics::play(Haptic::Error);
            self.toast("This phone is already paired with a server. Unpair it before you pair again.");
            cx.notify();
            return;
        }
        if self.account.is_some() {
            haptics::play(Haptic::Error);
            self.toast("Sign out before you pair with a self-hosted server.");
            cx.notify();
            return;
        }
        self.cancel_qr_pick();
        if self.pairing.is_none() {
            self.pairing = Some(self_hosted::PairForm::new(cx));
        }
        self.screen = Screen::SignIn;
        match jcode_mobile_core::pair_link::parse(url) {
            Ok(link) => {
                let Some((address, code)) = self.pairing_fields() else {
                    return;
                };
                address.update(cx, |input, cx| input.set_text(link.origin(), cx));
                code.update(cx, |input, cx| input.set_text(link.code().to_string(), cx));
                self.confirm_scanned(&link);
                cx.notify();
            }
            Err(error) => {
                haptics::play(Haptic::Error);
                self.pairing_status(error.message());
                cx.notify();
            }
        }
    }

    /// The two manual fields of the pairing form, when the form is open.
    fn pairing_fields(&self) -> Option<(Entity<TextInput>, Entity<TextInput>)> {
        let form = self.pairing.as_ref()?;
        Some((form.address.clone(), form.code.clone()))
    }

    /// Name the host and ask for the tap that sends the pairing request.
    fn confirm_scanned(&mut self, link: &jcode_mobile_core::pair_link::PairLink) {
        let text = format!(
            "Pair with {}? Check the address, then tap Pair and connect.",
            link.host_label()
        );
        self.pairing_status(&text);
    }
}

/// No QR code in the picture, or the picture has no QR code at all.
const NO_CODE: &str = "No QR code found in this picture. Use a screenshot of the code that jcode-pair prints.";
/// The picture format itself could not be read.
const UNREADABLE: &str = "Could not read this picture. Use a PNG or JPEG screenshot of the QR code.";
