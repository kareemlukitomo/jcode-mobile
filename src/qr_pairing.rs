//! Pictures for the pairing QR code: one from the gallery, one from the camera.
//!
//! Android returns the picture bytes through the JNI service bridge. The QR
//! code is decoded on the phone in [`jcode_mobile_core::qr_decode`] and the
//! link is checked in [`jcode_mobile_core::pair_link`]. Nothing is uploaded and
//! no network request is made while reading the code.
//!
//! The desktop preview has no picker and no camera, so the pairing screen
//! shows its buttons only on Android.

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use jcode_mobile_core::pair_link::{PairLink, PairLinkError};
use jcode_mobile_core::qr_decode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Largest picture side the decoder receives. A screenshot needs far less.
const MAX_PHOTO_SIDE: u32 = 2048;

/// What one picture turned out to hold.
#[derive(Debug)]
pub(crate) enum Reading {
    /// A valid pairing link. The host still needs the user's confirmation.
    Link(PairLink),
    /// A QR code that cannot start a pairing request.
    Foreign(PairLinkError),
    /// The picture was read, but it holds no QR code.
    NoCode,
    /// The picture is not a format the app can read, for example HEIC.
    Unreadable,
}

/// One picture picker result, with the request id that asked for it.
pub(crate) enum Event {
    Picture(Vec<u8>),
    Cancelled,
    Unavailable(&'static str),
}

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);
static TX: Mutex<Option<UnboundedSender<(u64, Event)>>> = Mutex::new(None);

/// A unique request id, so a late result never answers a newer tap.
pub(crate) fn next_request() -> u64 {
    NEXT_REQUEST.fetch_add(1, Ordering::Relaxed)
}

/// Channel of picture results. Call once from the app.
pub(crate) fn install() -> UnboundedReceiver<(u64, Event)> {
    let (tx, rx) = unbounded();
    *TX.lock().unwrap() = Some(tx);
    rx
}

#[cfg(target_os = "android")]
pub(crate) fn emit(request: u64, event: Event) {
    if let Some(tx) = TX.lock().unwrap().as_ref() {
        let _ = tx.unbounded_send((request, event));
    }
}

/// Status codes shared with PairQr.java.
#[cfg(target_os = "android")]
pub(crate) fn event_for_status(status: i32, bytes: Option<Vec<u8>>) -> Event {
    match status {
        0 => match bytes {
            Some(bytes) if !bytes.is_empty() => Event::Picture(bytes),
            _ => Event::Unavailable("Could not read this picture. Try another screenshot."),
        },
        2 => Event::Cancelled,
        4 => Event::Unavailable("This picture is too large. Take a screenshot of the QR code instead."),
        _ => Event::Unavailable("Could not read this picture. Try another screenshot."),
    }
}

/// True when this build can take a picture for the pairing QR code.
pub(crate) fn available() -> bool {
    cfg!(target_os = "android")
}

/// Open the gallery picker (`camera` false) or the camera app.
pub(crate) fn pick(request: u64, camera: bool) -> bool {
    #[cfg(target_os = "android")]
    {
        crate::android_services::qr_pick(request, camera)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (request, camera);
        false
    }
}

/// Close a picker that is no longer wanted.
pub(crate) fn cancel(request: u64) {
    #[cfg(target_os = "android")]
    crate::android_services::qr_cancel(request);
    #[cfg(not(target_os = "android"))]
    let _ = request;
}

/// Read a QR code from picture bytes. Runs on a background thread: it decodes
/// the photo, then the code, with no network access.
pub(crate) fn read_picture(bytes: &[u8]) -> Reading {
    let Some(photo) = crate::media::decode_photo(bytes, MAX_PHOTO_SIDE) else {
        return Reading::Unreadable;
    };
    let gray = photo.to_luma8();
    let Some(text) = qr_decode::decode_gray(gray.as_raw(), gray.width() as usize, gray.height() as usize)
    else {
        return Reading::NoCode;
    };
    match jcode_mobile_core::pair_link::parse(&text) {
        Ok(link) => Reading::Link(link),
        Err(error) => Reading::Foreign(error),
    }
}
