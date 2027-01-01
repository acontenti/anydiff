use egui::{Event, Key, Modifiers};

const SHIFT_COMMAND: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::COMMAND
};

/// Changes the keys of commands on a Mac into the keys that do the same on the other systems. The
/// rest of the window reads only those.
pub fn translate(events: &mut [Event]) {
    for event in events {
        if let Event::Key { key, modifiers, .. } = event
            && let Some((new_key, new_modifiers)) = command_key(*key, *modifiers)
        {
            (*key, *modifiers) = (new_key, new_modifiers);
        }
    }
}

fn command_key(key: Key, modifiers: Modifiers) -> Option<(Key, Modifiers)> {
    let Modifiers {
        alt,
        ctrl,
        shift,
        command,
        ..
    } = modifiers;
    let with_shift = |yes: Modifiers, no: Modifiers| if shift { yes } else { no };
    Some(match (key, ctrl, alt, command) {
        // Cmd+Tab goes to another application.
        (Key::Tab, true, false, false) => (key, with_shift(SHIFT_COMMAND, Modifiers::COMMAND)),
        (Key::G, false, false, true) => (Key::F3, with_shift(Modifiers::SHIFT, Modifiers::NONE)),
        // Cmd+H hides the application.
        (Key::F, false, true, true) => (Key::H, Modifiers::COMMAND),
        (Key::L, false, false, true) if !shift => (Key::G, Modifiers::COMMAND),
        (Key::R, false, false, true) if !shift => (Key::F5, Modifiers::NONE),
        (Key::Slash, false, false, true) if !shift => (Key::F1, Modifiers::NONE),
        (Key::ArrowDown, false, true, true) => (Key::F7, Modifiers::NONE),
        (Key::ArrowUp, false, true, true) => (Key::F7, Modifiers::SHIFT),
        _ => return None,
    })
}

/// A key that moves the cursor or deletes in the text of a side. Text fields have those of egui.
pub fn text_key(key: Key, modifiers: Modifiers) -> (Key, Modifiers) {
    let plain = Modifiers {
        shift: modifiers.shift,
        ..Modifiers::NONE
    };
    let command = Modifiers {
        shift: modifiers.shift,
        ..Modifiers::COMMAND
    };
    match (key, modifiers.alt, modifiers.command) {
        (Key::ArrowLeft, false, true) => (Key::Home, plain),
        (Key::ArrowRight, false, true) => (Key::End, plain),
        (Key::ArrowUp, false, true) => (Key::Home, command),
        (Key::ArrowDown, false, true) => (Key::End, command),
        (Key::ArrowLeft | Key::ArrowRight | Key::Backspace | Key::Delete, true, false) => {
            (key, command)
        }
        _ => (key, modifiers),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALT_COMMAND: Modifiers = Modifiers {
        alt: true,
        ..Modifiers::COMMAND
    };

    #[test]
    fn keys_of_commands() {
        let shift = Modifiers::SHIFT;
        for (key, modifiers, expected) in [
            (Key::Tab, Modifiers::CTRL, (Key::Tab, Modifiers::COMMAND)),
            (Key::Tab, Modifiers::CTRL | shift, (Key::Tab, SHIFT_COMMAND)),
            (Key::G, Modifiers::COMMAND, (Key::F3, Modifiers::NONE)),
            (Key::G, SHIFT_COMMAND, (Key::F3, shift)),
            (Key::L, Modifiers::COMMAND, (Key::G, Modifiers::COMMAND)),
            (Key::ArrowUp, ALT_COMMAND, (Key::F7, shift)),
        ] {
            assert_eq!(command_key(key, modifiers), Some(expected), "{key:?}");
        }
        for (key, modifiers) in [
            (Key::Tab, Modifiers::NONE),
            (Key::G, Modifiers::NONE),
            (Key::ArrowUp, Modifiers::ALT),
            (Key::S, Modifiers::COMMAND),
        ] {
            assert_eq!(command_key(key, modifiers), None, "{key:?}");
        }
    }

    #[test]
    fn keys_of_the_text() {
        let word = (Key::ArrowLeft, Modifiers::COMMAND);
        assert_eq!(text_key(Key::ArrowLeft, Modifiers::ALT), word);
        let line = (Key::Home, Modifiers::NONE);
        assert_eq!(text_key(Key::ArrowLeft, Modifiers::COMMAND), line);
        let select = (Key::End, SHIFT_COMMAND);
        assert_eq!(text_key(Key::ArrowDown, SHIFT_COMMAND), select);
        let plain = (Key::ArrowUp, Modifiers::NONE);
        assert_eq!(text_key(Key::ArrowUp, Modifiers::NONE), plain);
    }
}
