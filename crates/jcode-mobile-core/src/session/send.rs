//! A prompt is delivered when the server accepts it, not when the socket
//! takes the bytes. Keep the local row until then, and never claim delivery
//! for a prompt the server history does not have.
use super::{HashSet, Role, SessionImage, SessionState};

impl SessionState {
    /// Remember the local row of a prompt written to the socket.
    pub(super) fn begin_send(&mut self, entry: u64) {
        self.awaiting_accept = Some(entry);
        self.checking_send = None;
        self.unsent_sends.remove(&entry);
    }

    /// The server has the prompt. `MessageAccepted` proves it, and so does the
    /// stored prompt in a history snapshot.
    pub(super) fn accept_send(&mut self, entry: u64) {
        if self.awaiting_accept == Some(entry) {
            self.awaiting_accept = None;
        }
        if self.checking_send == Some(entry) {
            self.checking_send = None;
        }
        self.unsent_sends.remove(&entry);
    }

    /// The link died before the server accepted this prompt. Only a fresh
    /// history snapshot can say whether the server has it.
    pub(super) fn lose_send(&mut self) {
        if let Some(entry) = self.awaiting_accept.take() {
            self.checking_send = Some(entry);
        }
    }

    /// Rows that belong to a send the server has not accepted. History must
    /// keep them: the server snapshot cannot contain what it never received.
    pub(super) fn held_sends(&self) -> HashSet<u64> {
        self.awaiting_accept
            .iter()
            .chain(self.checking_send.iter())
            .copied()
            .chain(self.unsent_sends.keys().copied())
            .collect()
    }

    /// Settle an unconfirmed send against the prompts the snapshot stored.
    pub(super) fn settle_send(&mut self, accepted: &HashSet<u64>) {
        if let Some(entry) = self.awaiting_accept.filter(|entry| accepted.contains(entry)) {
            self.accept_send(entry);
        }
        let Some(entry) = self.checking_send else { return };
        if accepted.contains(&entry) {
            self.accept_send(entry);
            return;
        }
        self.checking_send = None;
        let Some(text) = self
            .transcript
            .iter()
            .find(|e| e.id == entry && e.role == Role::User)
            .map(|e| e.text.clone())
        else {
            return;
        };
        self.unsent_sends.insert(entry, text);
        // The server has no turn from this prompt, so nothing is running.
        self.is_processing = false;
    }

    /// Any assistant output for this session proves the server took the prompt.
    pub(super) fn accept_awaiting(&mut self) {
        if let Some(entry) = self.awaiting_accept {
            self.accept_send(entry);
        }
    }

    /// True while the server has not accepted the prompt just sent.
    pub fn accepting_send(&self) -> bool {
        self.awaiting_accept.is_some()
    }

    /// True when the link died before the server accepted this prompt and no
    /// history snapshot has decided yet.
    pub fn send_unconfirmed(&self, entry: u64) -> bool {
        self.checking_send == Some(entry)
    }

    /// True when the server history proved it never received this prompt.
    pub fn unsent_send(&self, entry: u64) -> bool {
        self.unsent_sends.contains_key(&entry)
    }

    /// Explicit user action: take an unsent prompt back for a retry. A send
    /// that is still pending or unconfirmed is never taken back.
    pub fn take_unsent_send(&mut self, entry: u64) -> Option<(String, Vec<SessionImage>)> {
        self.unsent_sends.remove(&entry)?;
        let index = self
            .transcript
            .iter()
            .position(|e| e.id == entry && e.role == Role::User)?;
        let row = self.transcript.remove(index);
        Some((row.text, self.take_draft_media(entry)))
    }

    /// A hidden continuation that resumes a turn the server reload
    /// interrupted. The shell sends it once the link is up.
    pub fn take_recovery_continuation(&mut self) -> Option<String> {
        self.recovery_continuation.take()
    }

    pub(super) fn forget_sends(&mut self) {
        self.awaiting_accept = None;
        self.checking_send = None;
        self.unsent_sends.clear();
    }
}
