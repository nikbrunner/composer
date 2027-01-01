use gpui::Keystroke;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Request {
    Close,
    Copy,
    Paste,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Input(String),
    PasteClipboard,
    Request(Request),
    Discard,
    Ignore,
}

pub fn printable(key: &Keystroke) -> bool {
    let mods = key.modifiers;
    !mods.platform
        && !mods.control
        && !mods.function
        && key
            .key_char
            .as_deref()
            .is_some_and(|s| !s.is_empty() && !s.chars().any(char::is_control))
}

pub fn action(key: &Keystroke, held: bool, prompt: bool) -> Action {
    let mods = key.modifiers;
    if prompt {
        return if !held && !mods.modified() && key.key_char.as_deref().unwrap_or(&key.key) == "q" {
            Action::Discard
        } else {
            Action::Ignore
        };
    }
    if mods.platform {
        if held || mods.control || mods.alt || mods.function {
            return Action::Ignore;
        }
        return match (key.key.as_str(), mods.shift) {
            ("w", false) => Action::Request(Request::Close),
            ("v", false) => Action::PasteClipboard,
            ("enter", false) => Action::Request(Request::Paste),
            ("enter", true) => Action::Request(Request::Copy),
            _ => Action::Ignore,
        };
    }
    let name = match key.key.as_str() {
        "escape" => "Esc",
        "enter" => "CR",
        "backspace" => "BS",
        "delete" => "Del",
        "tab" | "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown"
        | "insert" => &key.key,
        "space" if mods.control => "Space",
        k if k.starts_with('f') && k[1..].parse::<u8>().is_ok() => k,
        k if mods.control && k.chars().count() == 1 => k,
        _ => {
            let Some(text) = key.key_char.as_deref().filter(|s| !s.is_empty()) else {
                return Action::Ignore;
            };
            // nvim_input interprets angle-bracket key notation, even in insert mode.
            return Action::Input(text.replace('<', "<LT>"));
        }
    };
    let ctrl = if mods.control { "C-" } else { "" };
    let alt = if mods.alt { "M-" } else { "" };
    let shift = if mods.shift { "S-" } else { "" };
    Action::Input(format!("<{ctrl}{alt}{shift}{name}>"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &'static str, text: Option<&str>) -> Keystroke {
        let mut key = Keystroke::parse(name).unwrap();
        key.key_char = text.map(str::to_string);
        key
    }

    #[test]
    fn printable_leaves_shortcuts_and_control_keys_out_of_composition() {
        assert!(printable(&key("alt-e", Some("´"))));
        assert!(printable(&key("a", Some("あ"))));
        assert!(!printable(&key("enter", Some("\n"))));
        assert!(!printable(&key("cmd-v", Some("v"))));
        assert!(!printable(&key("ctrl-r", Some("r"))));
    }

    #[test]
    fn action_keeps_printable_text_literal_and_encodes_special_keys() {
        for (name, text, expected) in [
            ("shift-a", Some("A"), "A"),
            ("alt-s", Some("ß"), "ß"),
            ("q", Some("q"), "q"),
            ("<", Some("<Esc>"), "<LT>Esc>"),
            ("enter", Some("\n"), "<CR>"),
            ("shift-tab", Some("\t"), "<S-tab>"),
            ("ctrl-r", None, "<C-r>"),
            ("escape", None, "<Esc>"),
        ] {
            assert_eq!(
                action(&key(name, text), false, false),
                Action::Input(expected.into())
            );
        }
    }

    #[test]
    fn action_reserves_only_the_app_shortcuts() {
        for (name, expected) in [
            ("cmd-enter", Action::Request(Request::Paste)),
            ("cmd-shift-enter", Action::Request(Request::Copy)),
            ("cmd-w", Action::Request(Request::Close)),
            ("cmd-v", Action::PasteClipboard),
            ("cmd-alt-enter", Action::Ignore),
        ] {
            assert_eq!(action(&key(name, None), false, false), expected);
        }
    }

    #[test]
    fn action_only_discards_on_a_separate_unmodified_q() {
        let q = key("q", Some("q"));
        assert_eq!(action(&q, false, true), Action::Discard);
        assert_eq!(action(&q, true, true), Action::Ignore);
        for name in ["escape", "cmd-w", "cmd-enter", "ctrl-q", "shift-q", "a"] {
            assert_eq!(action(&key(name, None), false, true), Action::Ignore);
        }
    }
}
