//! Desktop notifications (toasts): [`Notification`] builder used by
//! [`Context::notify`](crate::Context::notify) and
//! [`Connection::notify`](crate::Connection::notify).
//!
//! The toast shows this app's name and icon (from the compositor handshake, so they
//! cannot be spoofed), the title and body, and expires after its timeout — critical
//! ones stay until dismissed. Clicking the toast focuses the app's window; the app
//! learns how it closed through
//! [`Context::on_notification_closed`](crate::Context::on_notification_closed).
//! Against a compositor without notification support the first `Notify` is answered
//! with an error and later calls become silent no-ops.

use alloc::string::String;

use maxos_proto::{MAX_NOTIF_BODY, MAX_NOTIF_TITLE, Request};

/// Notification urgency.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Urgency {
    /// Expires after its timeout (default 10 s).
    #[default]
    Normal,
    /// Stays until dismissed; shows over fullscreen windows.
    Critical,
}

impl Urgency {
    pub(crate) fn code(self) -> u8 {
        match self {
            Urgency::Normal => maxos_proto::URGENCY_NORMAL,
            Urgency::Critical => maxos_proto::URGENCY_CRITICAL,
        }
    }
}

/// A desktop notification to show. Build with [`Notification::new`], refine with the
/// builder methods, send with `cx.notify(n)` / `conn.notify(&n)`.
#[derive(Clone, Debug)]
pub struct Notification {
    pub(crate) id: u32,
    pub(crate) urgency: Urgency,
    pub(crate) timeout_ms: u32,
    pub(crate) title: String,
    pub(crate) body: String,
}

impl Notification {
    pub fn new(title: &str) -> Notification {
        Notification {
            id: 0,
            urgency: Urgency::Normal,
            timeout_ms: 0,
            title: String::from(title),
            body: String::new(),
        }
    }

    pub fn body(mut self, body: &str) -> Notification {
        self.body = String::from(body);
        self
    }

    pub fn urgency(mut self, urgency: Urgency) -> Notification {
        self.urgency = urgency;
        self
    }

    /// Expiry in ms (0 = compositor default; ignored for critical).
    pub fn timeout_ms(mut self, timeout_ms: u32) -> Notification {
        self.timeout_ms = timeout_ms;
        self
    }

    /// Client-chosen id: repeating it updates that toast in place instead of stacking
    /// a new one, and it is how close/closed events refer to it. `notify` assigns one
    /// when left 0 and returns it.
    pub fn id(mut self, id: u32) -> Notification {
        self.id = id;
        self
    }

    /// The wire request, with title/body truncated to the protocol limits.
    pub(crate) fn request(&self, id: u32) -> Request {
        Request::Notify {
            id,
            urgency: self.urgency.code(),
            timeout_ms: self.timeout_ms,
            title: truncate(&self.title, MAX_NOTIF_TITLE),
            body: truncate(&self.body, MAX_NOTIF_BODY),
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return String::from(s);
    }
    let cut = (0..=max).rev().find(|&k| s.is_char_boundary(k)).unwrap_or(0);
    String::from(&s[..cut])
}
