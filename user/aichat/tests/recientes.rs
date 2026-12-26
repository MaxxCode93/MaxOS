//! «Recientes»: varias conversaciones en memoria (Dec. 221).

use aichat::{ChatState, MAX_RECENTS};
use maxos_agent::Role;

fn say(s: &mut ChatState, text: &str) {
    s.messages.push((Role::User, String::from(text)));
}

#[test]
fn new_chat_keeps_the_previous_one() {
    let mut s = ChatState::new();
    s.new_chat(0, false);
    assert!(s.recent_titles().is_empty());
    say(&mut s, "uno\nsegunda linea");
    assert_eq!(s.current_row(), Some(0));
    s.new_chat(10, true);
    assert_eq!(s.current_row(), None);
    say(&mut s, "dos");
    assert_eq!(s.recent_titles(), ["dos", "uno"]);
}

#[test]
fn open_restores_messages_and_keeps_order() {
    let mut s = ChatState::new();
    say(&mut s, "uno");
    s.new_chat(10, true);
    say(&mut s, "dos");
    assert_eq!(s.open(1, 20, false), Some((10, true)));
    assert_eq!(s.current_row(), Some(1));
    assert_eq!(s.messages[0].1, "uno");
    assert_eq!(s.recent_titles(), ["dos", "uno"]);
    assert_eq!(s.open(1, 10, true), None);
    assert_eq!(s.open(5, 10, true), None);
    assert_eq!(s.open(0, 10, true), Some((20, false)));
}

#[test]
fn the_list_is_bounded() {
    let mut s = ChatState::new();
    for i in 0..MAX_RECENTS + 3 {
        s.new_chat(0, false);
        say(&mut s, &i.to_string());
    }
    let titles = s.recent_titles();
    assert_eq!(titles.len(), MAX_RECENTS);
    assert_eq!(titles[0], "8");
    assert_eq!(titles[MAX_RECENTS - 1], "3");
}
