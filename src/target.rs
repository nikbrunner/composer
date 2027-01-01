use gpui::{App, Image};
use std::sync::Arc;

pub struct Target {
    pub name: String,
    pub icon: Option<Arc<Image>>,
    pub text: String,
    pub copy_only: Option<&'static str>,
}

#[cfg(not(target_os = "macos"))]
impl Target {
    pub fn capture() -> Self {
        Self {
            name: "Clipboard".into(),
            icon: None,
            text: String::new(),
            copy_only: Some("Plain text copy only · Untested on this desktop"),
        }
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
        fn draft_capture();
        fn draft_name(length: *mut usize) -> *const u8;
        fn draft_icon(length: *mut usize) -> *const u8;
        fn draft_text(length: *mut usize) -> *const u8;
        fn draft_copy(plain: *const u8, plain_len: usize, html: *const u8, html_len: usize)
        -> bool;
        fn draft_can_paste() -> bool;
        fn draft_trusted() -> bool;
        fn draft_owns_copy() -> bool;
        fn draft_activate() -> bool;
        fn draft_paste_or_keep_copy() -> bool;
    }

    fn bytes(read: unsafe extern "C" fn(*mut usize) -> *const u8) -> Vec<u8> {
        let mut length = 0;
        // The capture owns immutable NSData objects for the lifetime of this process.
        unsafe {
            let data = read(&mut length);
            if data.is_null() {
                return Vec::new();
            }
            std::slice::from_raw_parts(data, length).to_vec()
        }
    }

    impl Target {
        pub fn capture() -> Self {
            unsafe { draft_capture() };
            let name = String::from_utf8_lossy(&bytes(draft_name)).into_owned();
            let icon = bytes(draft_icon);
            Self {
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
            }
        }

        pub fn copy(&self, markdown: &str, _: &mut App) -> bool {
            let html = crate::clipboard::formatted(markdown);
            unsafe { draft_copy(markdown.as_ptr(), markdown.len(), html.as_ptr(), html.len()) }
        }

        pub fn owns_copy(&self) -> bool {
            unsafe { draft_owns_copy() }
        }
        pub fn activate(&self) -> bool {
            unsafe { draft_activate() }
        }
        pub fn paste_or_keep_copy(&self) -> bool {
            unsafe { draft_paste_or_keep_copy() }
        }
    }
}
