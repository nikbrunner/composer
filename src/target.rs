use gpui::{App, Image};
use std::sync::Arc;

pub struct Target {
    pub name: String,
    pub icon: Option<Arc<Image>>,
    pub text: String,
    pub copy_only: Option<&'static str>,
}

impl Target {
    pub fn clipboard() -> Self {
        Self {
            name: "Clipboard".into(),
            icon: None,
            text: String::new(),
            copy_only: Some(if cfg!(target_os = "macos") {
                "Copy only"
            } else {
                "Plain text copy only · Untested on this desktop"
            }),
        }
    }

    pub fn invalidate(&mut self) {
        #[cfg(target_os = "macos")]
        macos::clear_target();
        // Keep the original text for change detection, not the app or its paste permission.
        *self = Self {
            text: std::mem::take(&mut self.text),
            ..Self::clipboard()
        };
    }
}

#[test]
fn first_window_starts_blank_without_a_paste_target() {
    let target = Target::clipboard();
    assert!(target.text.is_empty());
    assert!(target.copy_only.is_some());
    assert!(!target.activate());
}

#[test]
fn invalidation_keeps_the_original_text_but_cannot_activate_a_previous_chat() {
    let mut target = Target {
        name: "Chat".into(),
        icon: None,
        text: "original selection".into(),
        copy_only: None,
    };
    target.invalidate();
    assert_eq!(target.text, "original selection");
    assert_eq!(target.name, "Clipboard");
    assert!(target.copy_only.is_some());
    assert!(!target.activate());
}

#[cfg(not(target_os = "macos"))]
impl Target {
    pub fn capture(_source: i32) -> Option<Self> {
        None
    }

    pub fn copy(&self, markdown: &str, cx: &mut App) -> bool {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown.to_owned()));
        true
    }

    pub fn owns_copy(&self) -> bool {
        true
    }
    pub fn activate(&self) -> bool {
        false
    }
    pub fn paste_or_keep_copy(&self) -> bool {
        false
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use gpui::ImageFormat;

    unsafe extern "C" {
        fn draft_capture(source: i32) -> bool;
        fn draft_clear_target();
        fn draft_name(length: *mut usize) -> *const u8;
        fn draft_icon(length: *mut usize) -> *const u8;
        fn draft_text(length: *mut usize) -> *const u8;
        fn draft_copy(bytes: *const u8, length: usize) -> bool;
        fn draft_can_paste() -> bool;
        fn draft_trusted() -> bool;
        fn draft_owns_copy() -> bool;
        fn draft_activate() -> bool;
        fn draft_paste_or_keep_copy() -> bool;
    }

    #[cfg(all(test, feature = "resident-test"))]
    #[test]
    fn capture_rejects_a_focus_switch_before_reading_the_selection() {
        unsafe extern "C" {
            fn draft_capture_probe(source: i32, frontmost: i32, read: *mut bool) -> bool;
        }
        let mut read = false;
        assert!(!unsafe { draft_capture_probe(42, 91, &mut read) });
        assert!(!read);
        assert!(unsafe { draft_capture_probe(42, 42, &mut read) });
        assert!(read);
    }

    #[cfg(all(test, feature = "resident-test"))]
    #[test]
    fn draft_copy_offers_only_the_original_plain_text() {
        unsafe extern "C" {
            fn draft_item_matches_plain_text(bytes: *const u8, length: usize) -> bool;
        }
        let text = "  **café** 🌿  \n\n\t<keep me>\n";
        assert!(unsafe { draft_item_matches_plain_text(text.as_ptr(), text.len()) });
    }

    pub(super) fn clear_target() {
        unsafe { draft_clear_target() };
    }

    fn bytes(read: unsafe extern "C" fn(*mut usize) -> *const u8) -> Vec<u8> {
        let mut length = 0;
        // The capture owns immutable NSData objects until the next clear on this thread.
        unsafe {
            let data = read(&mut length);
            if data.is_null() {
                return Vec::new();
            }
            std::slice::from_raw_parts(data, length).to_vec()
        }
    }

    impl Target {
        pub fn capture(source: i32) -> Option<Self> {
            // A wake without an external target must not replace a selection with a blank draft.
            if !unsafe { draft_capture(source) } {
                return None;
            }
            let name = String::from_utf8_lossy(&bytes(draft_name)).into_owned();
            let icon = bytes(draft_icon);
            Some(Self {
                name: if name.is_empty() {
                    "Clipboard".into()
                } else {
                    name
                },
                icon: (!icon.is_empty())
                    .then(|| Arc::new(Image::from_bytes(ImageFormat::Png, icon))),
                text: String::from_utf8_lossy(&bytes(draft_text)).replace("\r\n", "\n"),
                copy_only: if !unsafe { draft_trusted() } {
                    Some("Copy only · Allow Accessibility for Paste")
                } else if !unsafe { draft_can_paste() } {
                    Some("Copy only")
                } else {
                    None
                },
            })
        }

        pub fn copy(&self, text: &str, _: &mut App) -> bool {
            unsafe { draft_copy(text.as_ptr(), text.len()) }
        }

        pub fn owns_copy(&self) -> bool {
            unsafe { draft_owns_copy() }
        }
        pub fn activate(&self) -> bool {
            self.copy_only.is_none() && unsafe { draft_activate() }
        }
        pub fn paste_or_keep_copy(&self) -> bool {
            self.copy_only.is_none() && unsafe { draft_paste_or_keep_copy() }
        }
    }
}
