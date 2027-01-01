use crate::{
    editor::{Editor, Event},
    grid::{Grid, LEFT, LINE_HEIGHT, Layout, ROWS, TOP},
    keys::{self, Action, Request},
    target::Target,
};
use gpui::{
    Bounds, Context, Div, ElementInputHandler, EntityInputHandler, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollEvent, UTF16Selection, Window, canvas, div, img, prelude::*, px, rgb,
};
use std::{ops::Range, path::PathBuf, rc::Rc, time::Duration};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Pending {
    Snapshot(u64, Request),
    Activation(u64),
}

fn take_snapshot(pending: &mut Option<Pending>, id: u64) -> Option<Request> {
    let Some(Pending::Snapshot(current, request)) = *pending else {
        return None;
    };
    if current != id {
        return None;
    }
    *pending = None;
    Some(request)
}

fn complete_activation(
    pending: &mut Option<Pending>,
    id: u64,
    paste: impl FnOnce() -> bool,
) -> Option<bool> {
    if *pending != Some(Pending::Activation(id)) {
        return None;
    }
    *pending = None;
    Some(paste())
}

pub struct Popup {
    focus: FocusHandle,
    target: Target,
    editor: Option<Editor>,
    grid: Rc<Grid>,
    layout: Layout,
    pending: Option<Pending>,
    prompt: bool,
    pasting: bool,
    error: Option<&'static str>,
    scrolling: f32,
    marked: String,
    marked_selection: Range<usize>,
}

impl Popup {
    pub fn new(
        target: Target,
        config: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let layout = Layout::new(window, cx);
        let mut error = None;
        let editor = match Editor::start(&target.text, config.as_deref(), layout.columns(), ROWS) {
            Ok((editor, events)) => {
                cx.spawn_in(window, async move |this, cx| {
                    while let Ok(event) = events.recv().await {
                        if !matches!(
                            this.update_in(cx, |popup, window, cx| {
                                popup.event(event, window, cx);
                                popup.editor.is_some()
                            }),
                            Ok(true)
                        ) {
                            return;
                        }
                    }
                    // Neovim can also exit via an Ex command.
                    let _ = this.update_in(cx, |popup, window, _| popup.close(window));
                })
                .detach();
                Some(editor)
            }
            Err(cause) => {
                eprintln!("{cause:#}");
                error = Some("Could not start Neovim. Check your nvim installation.");
                None
            }
        };
        cx.on_app_quit(|popup, _| {
            popup.editor.take();
            async {}
        })
        .detach();
        Self {
            focus,
            target,
            editor,
            grid: Rc::default(),
            layout,
            pending: None,
            prompt: false,
            pasting: false,
            error,
            scrolling: 0.,
            marked: String::new(),
            marked_selection: 0..0,
        }
    }

    fn close(&mut self, window: &mut Window) {
        self.editor.take();
        window.remove_window();
    }

    fn event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Redraw(events) => {
                if Rc::make_mut(&mut self.grid).redraw(&events) {
                    cx.notify();
                }
            }
            Event::Ready => cx.notify(),
            Event::StartupFailed(message) => {
                self.editor.take();
                self.pending = None;
                self.prompt = false;
                self.marked.clear();
                self.error = Some(message);
                cx.notify();
            }
            Event::Pasting(pasting) => {
                self.pasting = pasting;
                cx.notify();
            }
            Event::Quit => self.request(Request::Close, cx),
            Event::Text(id, text) => self.finish(id, &text, window, cx),
            Event::OtherBufferModified(id) => {
                if let Some(request) = take_snapshot(&mut self.pending, id) {
                    self.prompt = request == Request::Close;
                    self.error = Some("Another buffer has unsaved changes.");
                    cx.notify();
                }
            }
            Event::Error(message) => {
                if matches!(
                    self.pending.take(),
                    Some(Pending::Snapshot(_, Request::Close))
                ) {
                    self.prompt = true;
                }
                self.error = Some(message);
                cx.notify();
            }
        }
    }

    fn finish(&mut self, id: u64, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = take_snapshot(&mut self.pending, id) else {
            return;
        };
        if request == Request::Close {
            if text == self.target.text {
                self.close(window);
            } else {
                self.prompt = true;
                cx.notify();
            }
        } else if !self.target.copy(text, cx) {
            self.error = Some("Could not copy. Try again.");
            cx.notify();
        } else if request == Request::Paste && self.target.activate() {
            self.pending = Some(Pending::Activation(id));
            cx.spawn_in(window, async move |this, cx| {
                // AppKit updates the frontmost application on a later run loop turn.
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let _ = this.update_in(cx, |popup, window, cx| {
                    let Some(safe_to_close) = complete_activation(&mut popup.pending, id, || {
                        popup.target.paste_or_keep_copy()
                    }) else {
                        return;
                    };
                    popup.finish_copy(safe_to_close, window, cx);
                });
            })
            .detach();
        } else {
            self.finish_copy(self.target.owns_copy(), window, cx);
        }
    }

    fn finish_copy(&mut self, owns_copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        if owns_copy {
            self.close(window);
        } else {
            self.error = Some("Clipboard changed. Copy again to keep your draft.");
            cx.activate(true);
            window.activate_window();
            cx.notify();
        }
    }

    fn request(&mut self, action: Request, cx: &mut Context<Self>) {
        if !self.marked.is_empty() {
            self.error = Some("Finish composing the text first.");
            cx.notify();
            return;
        }
        if self.pending.is_some() {
            return;
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        let Ok(id) = editor.snapshot() else {
            return self.event_error(cx);
        };
        self.pending = Some(Pending::Snapshot(id, action));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |popup, cx| {
                if let Some(request) = take_snapshot(&mut popup.pending, id) {
                    if request == Request::Close {
                        popup.prompt = true;
                    } else {
                        popup.error = Some("Neovim is busy. Press Esc and try again.");
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn event_error(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        self.error = Some("Lost connection to Neovim.");
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        // Let AppKit compose printable input, including dead keys. Never send the raw
        // keystroke as well as the text committed by the input handler.
        if cfg!(target_os = "macos") && self.accepts_text_input(window, cx) && keys::printable(key)
        {
            return;
        }
        cx.stop_propagation();
        if event.is_held && (self.prompt || (key.key == "q" && !self.grid.inserting())) {
            return;
        }
        // New input cancels a delayed request. A late reply cannot close a newer edit.
        self.pending = None;
        let action = keys::action(key, event.is_held, self.prompt);
        if self.prompt || self.error.is_some() {
            self.prompt = false;
            if self.editor.is_some() {
                self.error = None;
            }
            cx.notify();
        }
        let Some(editor) = &mut self.editor else {
            if action == Action::Request(Request::Close) || key.key == "q" {
                self.close(window);
            }
            return;
        };
        let result = match action {
            Action::Discard => return self.close(window),
            Action::Input(keys) => editor.input(&keys),
            Action::PasteClipboard => {
                let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                    return;
                };
                editor.paste(&text)
            }
            Action::Ignore => return,
            Action::Request(request) => return self.request(request, cx),
        };
        if result.is_err() {
            self.event_error(cx);
        }
    }

    fn mouse(
        &mut self,
        position: Point<Pixels>,
        button: &str,
        action: &str,
        cx: &mut Context<Self>,
    ) {
        if self.prompt || self.pending.is_some() {
            return;
        }
        let (row, column) = self.layout.cell(position);
        if let Some(editor) = &mut self.editor
            && editor.mouse(button, action, row, column).is_err()
        {
            self.event_error(cx);
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.scrolling += f32::from(event.delta.pixel_delta(px(LINE_HEIGHT)).y);
        while self.scrolling.abs() >= LINE_HEIGHT {
            let direction = if self.scrolling > 0. { "up" } else { "down" };
            self.mouse(event.position, "wheel", direction, cx);
            self.scrolling -= self.scrolling.signum() * LINE_HEIGHT;
        }
    }

    fn footer(&self) -> Div {
        let footer = div()
            .flex()
            .items_center()
            .h(px(46.))
            .w_full()
            .px(px(23.))
            .border_t_1()
            .border_color(rgb(0x553640))
            .rounded_b(px(14.))
            .bg(rgb(0x3e252d))
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(0xd4bfd6));
        if self.prompt {
            return footer
                .justify_center()
                .gap(px(7.))
                .border_color(rgb(0x604044))
                .bg(rgb(0x422831))
                .text_color(rgb(0xe4d7b3))
                .text_size(px(14.))
                .when_some(self.error, |footer, message| footer.child(message))
                .child("Press")
                .child(
                    div()
                        .bg(rgb(0x55403b))
                        .border_1()
                        .border_color(rgb(0x908062))
                        .rounded(px(5.))
                        .px(px(6.))
                        .text_size(px(13.))
                        .line_height(px(20.))
                        .font_family(self.layout.font.family.clone())
                        .text_color(rgb(0xd0e08d))
                        .child("q"),
                )
                .child("to discard all changes");
        }
        if self.pasting {
            return footer
                .justify_center()
                .child("Neovim is still pasting. Press Esc to interrupt.");
        }
        if let Some(error) = self.error {
            return footer
                .justify_center()
                .text_color(rgb(0xe4d7b3))
                .child(error);
        }
        let shortcut = |label: &'static str, keys: &'static str| {
            div().flex().items_center().gap(px(8.)).child(label).child(
                div()
                    .text_size(px(14.))
                    .text_color(rgb(0xc5a6bf))
                    .child(keys),
            )
        };
        footer
            .gap(px(22.))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(px(8.))
                    .overflow_hidden()
                    .when_some(self.target.icon.clone(), |div, icon| {
                        div.child(img(icon).size(px(18.)))
                    })
                    .child(div().truncate().child(self.target.name.clone())),
            )
            .when_some(self.target.copy_only, |footer, reason| footer.child(reason))
            .child(shortcut(
                "Copy",
                if cfg!(target_os = "macos") {
                    "⇧⌘↵"
                } else {
                    "Super ↵"
                },
            ))
            .when(self.target.copy_only.is_none(), |footer| {
                footer.child(shortcut("Paste", "⌘↵").text_color(rgb(0xeddeed)))
            })
    }
}

// Expose the temporary composition only. Neovim owns all committed text and selection.
impl EntityInputHandler for Popup {
    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.editor.is_some() && self.grid.accepts_text() && !self.prompt
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.marked_selection.clone(),
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let utf16: Vec<_> = self.marked.encode_utf16().collect();
        String::from_utf16(utf16.get(range)?).ok()
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_text_input(window, cx) {
            return;
        }
        self.pending = None;
        self.marked = text.to_owned();
        let end = text.encode_utf16().count();
        self.marked_selection = selected.unwrap_or(end..end);
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_empty() {
            return;
        }
        let text = self.marked.clone();
        self.replace_text_in_range(None, &text, window, cx);
    }

    fn paste(&mut self, item: gpui::ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        self.pending = None;
        if std::mem::take(&mut self.prompt) {
            cx.notify();
            return;
        }
        if let Some(editor) = &self.editor
            && let Some(text) = item.text()
            && editor.paste(&text).is_err()
        {
            self.event_error(cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = &self.editor else { return };
        let composing = !self.marked.is_empty();
        self.marked.clear();
        self.marked_selection = 0..0;
        self.pending = None;
        self.error = None;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
        if text.is_empty() || !self.accepts_text_input(window, cx) {
            return;
        }
        let result =
            if !composing && text.chars().count() == 1 && !text.chars().any(char::is_control) {
                editor.input(&text.replace('<', "<LT>"))
            } else {
                editor.paste(text)
            };
        if result.is_err() {
            self.event_error(cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(self.grid.cursor_bounds(&self.layout))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for Popup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let grid = self.grid.clone();
        let layout = self.layout.clone();
        let focus = self.focus.clone();
        let view = cx.entity();
        let cursor = grid.cursor_bounds(&layout);
        let editor = div()
            .flex_1()
            .pt(px(TOP))
            .px(px(LEFT))
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    this.mouse(e.position, "left", "press", cx)
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if e.dragging() {
                    this.mouse(e.position, "left", "drag", cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| {
                    this.mouse(e.position, "left", "release", cx)
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| {
                    this.mouse(e.position, "left", "release", cx)
                }),
            )
            .on_scroll(cx.listener(Self::scroll))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, view), cx);
                        grid.paint(&layout, bounds.origin, window, cx);
                    },
                )
                .size_full(),
            );
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .flex()
            .flex_col()
            .rounded(px(14.))
            .bg(rgb(self.grid.background))
            .child(editor)
            .when(!self.marked.is_empty(), |root| {
                root.child(
                    div()
                        .absolute()
                        .left(cursor.origin.x)
                        .top(cursor.origin.y)
                        .right(px(LEFT))
                        .overflow_hidden()
                        .font_family(self.layout.font.family.clone())
                        .text_size(px(16.))
                        .line_height(px(LINE_HEIGHT))
                        .text_color(rgb(0xd0e08d))
                        .bg(rgb(self.grid.background))
                        .whitespace_nowrap()
                        .child(self.marked.clone()),
                )
            })
            .child(self.footer())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canceled_close_and_stale_timeout_cannot_complete_a_new_request() {
        let mut pending = Some(Pending::Snapshot(4, Request::Close));
        assert_eq!(pending.take(), Some(Pending::Snapshot(4, Request::Close)));
        assert_eq!(take_snapshot(&mut pending, 4), None);
        pending = Some(Pending::Snapshot(6, Request::Copy));
        assert_eq!(take_snapshot(&mut pending, 4), None);
        assert_eq!(take_snapshot(&mut pending, 6), Some(Request::Copy));
        assert_eq!(take_snapshot(&mut pending, 6), None);
    }

    #[test]
    fn clipboard_loss_keeps_the_draft_and_canceled_activation_never_pastes() {
        let mut pending = Some(Pending::Activation(8));
        assert_eq!(
            complete_activation(&mut pending, 6, || panic!("stale paste")),
            None
        );
        assert_eq!(complete_activation(&mut pending, 8, || false), Some(false));
        assert_eq!(pending, None);
        assert_eq!(
            complete_activation(&mut pending, 8, || panic!("duplicate paste")),
            None
        );
    }
}
