//! Input as a host's windows name it, for hosts that pass it on to a
//! [`Session`](crate::Session).

use folio_component::{Key, PointerKind};

/// A key named as the DOM names it (`KeyboardEvent.key`), as a dynamic
/// element receives it; `None` for a key none receives.
pub fn key_named(name: &str) -> Option<Key> {
    Some(match name {
        "Enter" => Key::Enter,
        "Escape" => Key::Escape,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "ArrowLeft" => Key::Left,
        "ArrowRight" => Key::Right,
        "ArrowUp" => Key::Up,
        "ArrowDown" => Key::Down,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        _ => {
            let mut chars = name.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            Key::Char(c)
        }
    })
}

/// Pointer input named `down`, `move`, `up` or `click`; `None` for any
/// other name.
pub fn pointer_named(name: &str) -> Option<PointerKind> {
    Some(match name {
        "down" => PointerKind::Down,
        "move" => PointerKind::Move,
        "up" => PointerKind::Up,
        "click" => PointerKind::Click,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_pointer_kinds_are_read_as_the_dom_names_them() {
        assert_eq!(key_named("ArrowRight"), Some(Key::Right));
        assert_eq!(key_named(" "), Some(Key::Char(' ')));
        assert_eq!(key_named("a"), Some(Key::Char('a')));
        assert_eq!(key_named("Shift"), None);
        assert_eq!(pointer_named("down"), Some(PointerKind::Down));
        assert_eq!(pointer_named("wheel"), None);
    }
}
