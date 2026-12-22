#[path = "common/raw.rs"]
mod raw;

use maxos_wm::keymap::evdev;
use maxos_wm::{ElevationRequest, HostAction, SessionState, SessionUser};
use raw::Raw;

#[test]
fn initials_and_lock_flow() {
    let u1 = SessionUser {
        id: 1,
        username: String::from("admin"),
        display_name: String::from("Admin"),
        is_admin: true,
        has_password: false,
    };
    let u2 = SessionUser {
        id: 2,
        username: String::from("maria"),
        display_name: String::from("María"),
        is_admin: false,
        has_password: true,
    };
    assert_eq!(u1.initials(), "AD");
    assert_eq!(u2.initials(), "MA");

    let mut r = Raw::new();
    r.eng.set_session_users(vec![u1, u2], 1);
    r.eng.set_session_state(SessionState::Login);
    assert_eq!(r.eng.session_state(), SessionState::Login);

    // Tab switches to second user, typing + Enter emits LoginAttempt for user 2.
    r.eng.key(10, evdev::KEY_TAB, true);
    r.eng.key(11, evdev::KEY_TAB, false);
    r.eng.key(12, evdev::KEY_1, true);
    r.eng.key(13, evdev::KEY_1, false);
    r.eng.key(14, evdev::KEY_0, true);
    r.eng.key(15, evdev::KEY_0, false);
    r.eng.key(16, evdev::KEY_ENTER, true);
    r.eng.key(17, evdev::KEY_ENTER, false);

    let mut got_login = None;
    while let Some(a) = r.eng.next_action() {
        if let HostAction::LoginAttempt { user_id, password } = a {
            got_login = Some((user_id, password));
        }
    }
    assert_eq!(got_login, Some((2, String::from("10"))));

    r.eng.login_succeeded(2);
    assert_eq!(r.eng.session_state(), SessionState::Active);

    // Win+L locks session.
    r.eng.key(20, evdev::KEY_LEFTMETA, true);
    r.eng.key(21, 38, true); // KEY_L = 38
    r.eng.key(22, 38, false);
    r.eng.key(23, evdev::KEY_LEFTMETA, false);
    assert_eq!(r.eng.session_state(), SessionState::Locked);
}

#[test]
fn elevation_modal_cancel_and_authorize() {
    let mut r = Raw::new();
    r.eng.open_elevation(ElevationRequest {
        id: 42,
        app_name: String::from("Ajustes"),
        capability: String::from("CAP_NET_ADMIN"),
        description: String::from("Configurar red"),
    });

    r.eng.key(10, evdev::KEY_1, true);
    r.eng.key(11, evdev::KEY_1, false);
    r.eng.key(12, evdev::KEY_ENTER, true);
    r.eng.key(13, evdev::KEY_ENTER, false);

    let mut resp = None;
    while let Some(a) = r.eng.next_action() {
        if let HostAction::ElevationResponse { id, approved, password } = a {
            resp = Some((id, approved, password));
        }
    }
    assert_eq!(resp, Some((42, true, String::from("1"))));

    r.eng.elevation_error("Incorrect");
    r.eng.key(20, evdev::KEY_ESC, true);
    r.eng.key(21, evdev::KEY_ESC, false);
    let mut cancel_resp = None;
    while let Some(a) = r.eng.next_action() {
        if let HostAction::ElevationResponse { id, approved, .. } = a {
            cancel_resp = Some((id, approved));
        }
    }
    assert_eq!(cancel_resp, Some((42, false)));
}
