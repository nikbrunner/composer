mod editor;
mod grid;
mod keys;
mod popup;
mod target;

use anyhow::Result;
use gpui::{
    App, AppContext, Bounds, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowOptions, px, size,
};

#[cfg(all(target_os = "macos", not(feature = "resident-test")))]
#[repr(C)]
#[derive(Clone, Copy)]
struct Shortcut {
    key_code: u32,
    modifiers: u32,
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn draft_intercept_quit(callback: extern "C" fn() -> bool) -> bool;
    #[cfg(not(feature = "resident-test"))]
    static DRAFT_DEFAULT_SHORTCUT: Shortcut;
    #[cfg(not(feature = "resident-test"))]
    fn draft_register_shortcut(shortcut: Shortcut, callback: extern "C" fn(i32)) -> bool;
    #[cfg(feature = "resident-test")]
    fn draft_prepare_fixture() -> i32;
    fn draft_cancel_quit();
    fn draft_allow_quit() -> bool;
    fn draft_show();
}

#[cfg(target_os = "macos")]
enum NativeEvent {
    Quit,
    Shortcut(i32),
    #[cfg(feature = "resident-test")]
    FixtureClosed,
}

#[cfg(target_os = "macos")]
static EVENTS: std::sync::OnceLock<async_channel::Sender<NativeEvent>> = std::sync::OnceLock::new();

#[cfg(target_os = "macos")]
fn native_events() -> Result<async_channel::Receiver<NativeEvent>> {
    extern "C" fn request_quit() -> bool {
        EVENTS
            .get()
            .is_some_and(|sender| sender.try_send(NativeEvent::Quit).is_ok())
    }
    let (sender, receiver) = async_channel::unbounded();
    EVENTS
        .set(sender)
        .map_err(|_| anyhow::anyhow!("Native event handler already installed"))?;
    if !unsafe { draft_intercept_quit(request_quit) } {
        anyhow::bail!("Cannot protect unsaved drafts on this version of GPUI.");
    }
    Ok(receiver)
}

#[cfg(all(target_os = "macos", feature = "resident-test"))]
fn fixture_events(
    mut input: impl std::io::BufRead,
    sender: &async_channel::Sender<NativeEvent>,
    parent: i32,
) {
    let mut line = Vec::new();
    while let Ok(1..) = input.read_until(b'\n', &mut line) {
        if line == b"wake\n" && sender.try_send(NativeEvent::Shortcut(parent)).is_err() {
            return;
        }
        line.clear();
    }
    // The test runner closes the pipe on completion, including failure or early exit.
    let _ = sender.try_send(NativeEvent::FixtureClosed);
}

#[cfg(all(test, target_os = "macos", feature = "resident-test"))]
#[test]
fn fixture_wakes_from_its_parent_once_per_complete_command_then_quits_on_eof() {
    let (sender, events) = async_channel::unbounded();
    fixture_events(&b"wake\nother\nwake\nwake"[..], &sender, 42);
    assert!(matches!(events.try_recv(), Ok(NativeEvent::Shortcut(42))));
    assert!(matches!(events.try_recv(), Ok(NativeEvent::Shortcut(42))));
    assert!(matches!(events.try_recv(), Ok(NativeEvent::FixtureClosed)));
    assert!(events.is_empty());
}

#[cfg(all(target_os = "macos", not(feature = "resident-test")))]
extern "C" fn shortcut_pressed(source: i32) {
    if let Some(sender) = EVENTS.get() {
        let _ = sender.try_send(NativeEvent::Shortcut(source));
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn native_events_install_the_quit_guard_and_keep_each_shortcut_source() {
    let events = native_events().unwrap();
    assert!(events.is_empty());
    #[cfg(feature = "resident-test")]
    {
        unsafe extern "C" {
            fn draft_quit_probe() -> bool;
        }
        assert!(unsafe { draft_quit_probe() });
        assert!(matches!(events.try_recv(), Ok(NativeEvent::Quit)));
        assert!(matches!(events.try_recv(), Ok(NativeEvent::Quit)));
        assert!(events.is_empty());
    }
    #[cfg(not(feature = "resident-test"))]
    {
        shortcut_pressed(42);
        shortcut_pressed(91);
        assert!(matches!(events.try_recv(), Ok(NativeEvent::Shortcut(42))));
        assert!(matches!(events.try_recv(), Ok(NativeEvent::Shortcut(91))));
    }
}

fn quit(cx: &mut App) {
    #[cfg(target_os = "macos")]
    if unsafe { draft_allow_quit() } {
        return;
    }
    cx.quit();
}

fn main() -> Result<()> {
    #[cfg(all(target_os = "macos", feature = "resident-test"))]
    let fixture_parent = {
        let parent = unsafe { draft_prepare_fixture() };
        anyhow::ensure!(parent > 1, "Expected ComposerFixture with piped stdin");
        parent
    };
    let app = gpui_platform::application();
    #[cfg(target_os = "macos")]
    let events = native_events()?;
    #[cfg(all(target_os = "macos", feature = "resident-test"))]
    {
        let sender = EVENTS.get().expect("native events initialized");
        std::thread::Builder::new()
            .name("fixture-input".into())
            .spawn(move || {
                fixture_events(std::io::stdin().lock(), sender, fixture_parent);
            })?;
    }
    #[cfg(target_os = "macos")]
    app.on_reopen(|cx| {
        if let Some(handle) = cx
            .windows()
            .first()
            .and_then(|w| w.downcast::<popup::Popup>())
        {
            let _ = handle.update(cx, popup::Popup::reopen);
        }
    });
    app.run(move |cx: &mut App| {
        #[cfg(all(target_os = "macos", not(feature = "resident-test")))]
        let shortcut_error =
            (!unsafe { draft_register_shortcut(DRAFT_DEFAULT_SHORTCUT, shortcut_pressed) })
                .then_some(
                    "Hyper-D is unavailable. Check other apps’ shortcuts, then restart Composer.",
                );
        #[cfg(any(not(target_os = "macos"), feature = "resident-test"))]
        let shortcut_error = None;
        #[cfg(target_os = "macos")]
        keys::set_menus(cx);
        let bounds = Bounds::centered(None, size(px(704.), px(404.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            app_owns_titlebar_drag: true,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        cx.on_window_closed(|cx, _| quit(cx)).detach();
        let open = cx.open_window(options, move |window, cx| {
            #[cfg(target_os = "macos")]
            window.set_native_titlebar_visibility(false);
            cx.new(|cx| popup::Popup::new(shortcut_error, window, cx))
        });
        cx.spawn(async move |cx| match open.await {
            Ok(handle) => {
                cx.update(|cx| cx.activate(true));
                #[cfg(target_os = "macos")]
                while let Ok(event) = events.recv().await {
                    match event {
                        NativeEvent::Quit => {
                            if handle
                                .update(cx, popup::Popup::request_native_quit)
                                .is_err()
                            {
                                unsafe { draft_cancel_quit() };
                            }
                        }
                        NativeEvent::Shortcut(source) => {
                            let _ = handle
                                .update(cx, |popup, window, cx| popup.wake(source, window, cx));
                        }
                        #[cfg(feature = "resident-test")]
                        NativeEvent::FixtureClosed => {
                            cx.update(quit);
                            break;
                        }
                    };
                }
                #[cfg(not(target_os = "macos"))]
                let _ = handle;
            }
            Err(error) => {
                eprintln!("Could not open Composer: {error}");
                cx.update(quit);
            }
        })
        .detach();
    });
    Ok(())
}
