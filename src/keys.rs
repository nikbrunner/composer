use gpui::Keystroke;

#[cfg(target_os = "macos")]
gpui::actions!(composer, [Hide, CloseWindow, Quit, DiscardDraft]);

#[cfg(target_os = "macos")]
pub fn set_menus(cx: &mut gpui::App) {
    use gpui::{KeyBinding, Menu, MenuItem};
    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
    cx.set_menus([
        Menu::new("Composer").items([
            MenuItem::action("Hide Composer", Hide),
            MenuItem::separator(),
            MenuItem::action("Quit Composer", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("Close Window", CloseWindow),
            MenuItem::separator(),
            MenuItem::action("Discard Draft…", DiscardDraft),
        ]),
    ]);
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Request {
    Quit,
    Discard,
    Wake(i32),
    Copy,
    Paste,
}

#[derive(Debug, PartialEq)]
pub enum Input {
    Key(String),
    Text(String),
    Paste(String),
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Input(Input),
    PasteClipboard,
    Request(Request),
    Close,
    Confirm,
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
            Action::Confirm
        } else {
            Action::Ignore
        };
    }
    if mods.platform {
        if held || mods.control || mods.alt || mods.function {
            return Action::Ignore;
        }
        return match (key.key.as_str(), mods.shift) {
            ("w", false) => Action::Close,
            ("q", false) if cfg!(target_os = "macos") => Action::Request(Request::Quit),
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
            return Action::Input(Input::Text(text.into()));
        }
    };
    let ctrl = if mods.control { "C-" } else { "" };
    let alt = if mods.alt { "M-" } else { "" };
    let shift = if mods.shift { "S-" } else { "" };
    Action::Input(Input::Key(format!("<{ctrl}{alt}{shift}{name}>")))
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
            ("<", Some("<Esc>"), "<Esc>"),
        ] {
            assert_eq!(
                action(&key(name, text), false, false),
                Action::Input(Input::Text(expected.into()))
            );
        }
        for (name, text, expected) in [
            ("enter", Some("\n"), "<CR>"),
            ("shift-tab", Some("\t"), "<S-tab>"),
            ("ctrl-r", None, "<C-r>"),
            ("escape", None, "<Esc>"),
        ] {
            assert_eq!(
                action(&key(name, text), false, false),
                Action::Input(Input::Key(expected.into()))
            );
        }
    }

    #[test]
    fn action_reserves_only_the_app_shortcuts() {
        for (name, expected) in [
            ("cmd-enter", Action::Request(Request::Paste)),
            ("cmd-shift-enter", Action::Request(Request::Copy)),
            ("cmd-w", Action::Close),
            #[cfg(target_os = "macos")]
            ("cmd-q", Action::Request(Request::Quit)),
            ("cmd-v", Action::PasteClipboard),
            ("cmd-alt-enter", Action::Ignore),
        ] {
            assert_eq!(action(&key(name, None), false, false), expected);
        }
    }

    #[test]
    fn action_only_discards_on_a_separate_unmodified_q() {
        let q = key("q", Some("q"));
        assert_eq!(action(&q, false, true), Action::Confirm);
        assert_eq!(action(&q, true, true), Action::Ignore);
        for name in [
            "escape",
            "cmd-w",
            "cmd-q",
            "cmd-enter",
            "ctrl-q",
            "shift-q",
            "a",
        ] {
            assert_eq!(action(&key(name, None), false, true), Action::Ignore);
        }
    }
}
