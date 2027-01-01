#[cfg(any(target_os = "macos", test))]
mod clipboard;
mod editor;
mod grid;
mod keys;
mod popup;
mod target;

use anyhow::{Result, bail};
use gpui::{
    App, AppContext, Bounds, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowOptions, px, size,
};
use std::{env, path::PathBuf};

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let config = match (args.next(), args.next(), args.next()) {
        (None, None, None) => None,
        (Some(flag), Some(path), None) if flag == "--config" => {
            Some(PathBuf::from(path).canonicalize()?)
        }
        _ => bail!("usage: composer [--config /path/to/init.lua]"),
    };
    // GPUI may activate the process as soon as its event loop starts.
    let target = target::Target::capture();
    let platform = gpui_platform::current_platform(false);
    #[cfg(target_os = "macos")]
    platform.set_activation_policy(gpui::ActivationPolicy::Accessory);
    gpui::Application::with_platform(platform).run(move |cx: &mut App| {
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
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let open = cx.open_window(options, move |window, cx| {
            #[cfg(target_os = "macos")]
            window.set_native_titlebar_visibility(false);
            cx.new(|cx| popup::Popup::new(target, config, window, cx))
        });
        cx.spawn(async move |cx| match open.await {
            Ok(_) => cx.update(|cx| cx.activate(true)),
            Err(error) => {
                eprintln!("Could not open Composer: {error}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}
