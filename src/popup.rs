use crate::{
    editor::{Editor, Event},
    grid::{Grid, LEFT, LINE_HEIGHT, Layout, ROWS, TOP},
    keys::{self, Action, Input, Request},
    target::Target,
};
use gpui::{
    Bounds, Context, Div, ElementInputHandler, EntityInputHandler, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollEvent, UTF16Selection, Window, canvas, div, img, prelude::*, px, rgb,
};
use std::{ops::Range, rc::Rc, time::Duration};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Pending {
    Snapshot(u64, Request),
    Activation(u64),
}

struct Reset {
    id: u64,
    target: Target,
    hide: bool,
    input: Vec<Input>,
}

impl Input {
    fn send(&self, editor: &Editor) -> anyhow::Result<()> {
        match self {
            Self::Key(key) => editor.input(key),
            // nvim_input interprets angle-bracket key notation, even in insert mode.
            Self::Text(text) => editor.input(&text.replace('<', "<LT>")),
            Self::Paste(text) => editor.paste(text),
        }
    }

    fn escape(&self) -> bool {
        matches!(self, Self::Key(key) if key == "<Esc>")
    }
}

fn send_input(editor: &Editor, reset: Option<&mut Reset>, input: Input) -> anyhow::Result<()> {
    let Some(reset) = reset else {
        return input.send(editor);
    };
    // A failed reset can restore a normal-mode buffer where typing x deletes text.
    if input.escape() {
        editor.interrupt_reset()?;
    }
    reset.input.push(input);
    Ok(())
}

impl Reset {
    fn new(id: u64, target: Target, hide: bool) -> Self {
        Self {
            id,
            target,
            hide,
            input: Vec::new(),
        }
    }

    fn replay(&self, editor: &Editor) -> anyhow::Result<()> {
        self.input.iter().try_for_each(|input| input.send(editor))
    }

    fn interrupted(&mut self) {
        if let Some(index) = self.input.iter().position(Input::escape) {
            self.input.remove(index);
        }
    }

    fn unsent_text(&self) -> String {
        self.input
            .iter()
            .map(|input| match input {
                Input::Text(text) | Input::Paste(text) => text.as_str(),
                Input::Key(key) if key == "<CR>" => "\n",
                Input::Key(key) if key == "<tab>" => "\t",
                Input::Key(_) => "",
            })
            .collect()
    }
}

#[derive(Debug, PartialEq)]
enum Prompt {
    Quit,
    Discard(Option<String>),
}

#[derive(Debug, PartialEq)]
enum AfterSnapshot {
    Quit,
    Confirm(Prompt),
    MissingDraft,
    Resume,
    Capture(i32, String),
    Copy { text: String, paste: bool },
}

fn after_snapshot(request: Request, original: &str, text: Option<String>) -> AfterSnapshot {
    match (request, text) {
        (Request::Discard, text) => AfterSnapshot::Confirm(Prompt::Discard(text)),
        (_, None) => AfterSnapshot::MissingDraft,
        (Request::Quit, Some(text)) if text == original => AfterSnapshot::Quit,
        (Request::Quit, Some(_)) => AfterSnapshot::Confirm(Prompt::Quit),
        (Request::Wake(_), Some(text)) if text != original => AfterSnapshot::Resume,
        (Request::Wake(source), Some(text)) => AfterSnapshot::Capture(source, text),
        (Request::Copy | Request::Paste, Some(text)) => AfterSnapshot::Copy {
            text,
            paste: request == Request::Paste,
        },
    }
}

fn cancel_pending(pending: &mut Option<Pending>, reset: &mut Option<Reset>) {
    *pending = None;
    // Reset is already in Neovim's input queue. New keys follow it and must stay visible.
    if let Some(reset) = reset {
        reset.hide = false;
    }
}

fn begin_key(action: &Action, pending: &mut Option<Pending>, reset: &mut Option<Reset>) -> bool {
    // A repeat would snapshot the blank draft queued after the successful copy.
    if reset.is_some()
        && matches!(
            action,
            Action::Request(Request::Copy | Request::Paste) | Action::Ignore
        )
    {
        return false;
    }
    cancel_pending(pending, reset);
    true
}

#[cfg(any(target_os = "macos", test))]
fn focus_lost(pending: &mut Option<Pending>) {
    if matches!(
        pending,
        Some(Pending::Snapshot(
            _,
            Request::Quit | Request::Discard | Request::Copy | Request::Paste
        ))
    ) {
        *pending = None;
    }
}

fn should_close_on_q(pending: Option<Pending>, prompt: Option<&Prompt>) -> bool {
    // The q key canceled older work, so any remaining request came after it.
    pending.is_none() && prompt.is_none()
}

fn accepts_text(reset: Option<&Reset>, grid_accepts_text: bool, marked: &str) -> bool {
    // Input is queued behind reset. Use the incoming mode, not the old grid's mode.
    !marked.is_empty() || reset.map_or(grid_accepts_text, |reset| reset.target.text.is_empty())
}

fn take_reset(reset: &mut Option<Reset>, id: u64) -> Option<Reset> {
    if reset.as_ref()?.id != id {
        return None;
    }
    reset.take()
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
    reset: Option<Reset>,
    recovery: String,
    prompt: Option<Prompt>,
    #[cfg(target_os = "macos")]
    native_quit: Option<gpui::Subscription>,
    pasting: bool,
    error: Option<&'static str>,
    scrolling: f32,
    marked: String,
    marked_selection: Range<usize>,
}

impl Popup {
    pub fn new(
        shortcut_error: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let layout = Layout::new(window, cx);
        let mut error = shortcut_error;
        let target = Target::clipboard();
        let editor = match Editor::start(&target.text, None, layout.columns(), ROWS) {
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
                    let _ = this.update_in(cx, |popup, window, _| popup.quit(window));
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
        #[cfg(target_os = "macos")]
        {
            let popup = cx.weak_entity();
            window.on_window_should_close(cx, move |window, cx| {
                let _ = popup.update(cx, |popup, cx| popup.close(window, cx));
                false
            });
            let mut active = window.is_window_active();
            cx.observe_window_activation(window, move |popup, window, cx| {
                if active == window.is_window_active() {
                    return;
                }
                active = window.is_window_active();
                if active {
                    popup.focus.focus(window, cx);
                    if matches!(popup.pending, Some(Pending::Activation(_))) {
                        popup.pending = None;
                        popup.invalidate_target();
                    }
                } else if !matches!(popup.pending, Some(Pending::Activation(_))) {
                    // A chat can change even when the previous app and process stay the same.
                    popup.invalidate_target();
                    popup.prompt = None;
                    focus_lost(&mut popup.pending);
                }
                cx.notify();
            })
            .detach();
        }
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
            reset: None,
            recovery: String::new(),
            prompt: None,
            #[cfg(target_os = "macos")]
            native_quit: None,
            pasting: false,
            error,
            scrolling: 0.,
            marked: String::new(),
            marked_selection: 0..0,
        }
    }

    fn quit(&mut self, window: &mut Window) {
        #[cfg(target_os = "macos")]
        self.native_quit.take();
        self.editor.take();
        window.remove_window();
    }

    fn invalidate_target(&mut self) {
        self.target.invalidate();
        if let Some(reset) = &mut self.reset {
            reset.target.invalidate();
        }
    }

    fn show(&self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        unsafe {
            crate::draft_show()
        };
        #[cfg(not(target_os = "macos"))]
        cx.activate(true);
        window.activate_window();
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn leave_target(&mut self) {
        cancel_pending(&mut self.pending, &mut self.reset);
        self.invalidate_target();
        self.prompt = None;
    }

    #[cfg(target_os = "macos")]
    pub fn reopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_target();
        self.show(window, cx);
    }

    #[cfg(target_os = "macos")]
    pub fn wake(&mut self, source: i32, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_target();
        if window.is_window_active()
            || self.editor.is_none()
            || !self.marked.is_empty()
            || self.pasting
        {
            self.show(window, cx);
        } else {
            self.request(Request::Wake(source), window, cx);
            cx.notify();
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !cfg!(target_os = "macos") || self.editor.is_none() {
            return self.request_quit(window, cx);
        }
        if self.composing(cx) {
            return;
        }
        self.leave_target();
        cx.notify();
        cx.hide();
    }

    #[cfg(target_os = "macos")]
    pub fn request_native_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_quit(window, cx);
        if self.editor.is_none() {
            return;
        }
        // Closing the window approves the original AppKit request. Every other exit cancels it.
        self.native_quit = Some(cx.observe_self(|popup, _| popup.check_native_quit()));
        self.check_native_quit();
    }

    #[cfg(target_os = "macos")]
    fn check_native_quit(&mut self) {
        if !matches!(self.pending, Some(Pending::Snapshot(_, Request::Quit)))
            && !matches!(self.prompt, Some(Prompt::Quit))
            && self.native_quit.take().is_some()
        {
            unsafe { crate::draft_cancel_quit() };
        }
    }

    fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_none() {
            return self.quit(window);
        }
        let confirming = matches!(self.prompt, Some(Prompt::Quit));
        if !window.is_window_active() {
            self.invalidate_target();
            if confirming || !self.marked.is_empty() {
                self.show(window, cx);
            }
        }
        if !confirming {
            self.request(Request::Quit, window, cx);
        }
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
                self.reset = None;
                self.prompt = None;
                self.marked.clear();
                self.error = Some(message);
                self.show(window, cx);
            }
            Event::Pasting(pasting) => {
                self.pasting = pasting;
                cx.notify();
            }
            Event::Quit => {
                if should_close_on_q(self.pending, self.prompt.as_ref()) {
                    self.close(window, cx);
                }
            }
            Event::Text(id, text) => self.finish(id, Some(text), window, cx),
            Event::MissingDraft(id) => self.finish(id, None, window, cx),
            Event::OtherBufferModified(id) => {
                if let Some(request) = take_snapshot(&mut self.pending, id) {
                    self.snapshot_failed(
                        request,
                        "Another buffer has unsaved changes.",
                        window,
                        cx,
                    );
                }
            }
            Event::ResetInterrupted => {
                if let Some(reset) = &mut self.reset {
                    reset.interrupted();
                }
            }
            Event::Reset(id) => {
                if let Some(reset) = take_reset(&mut self.reset, id) {
                    if let Some(editor) = &self.editor
                        && reset.replay(editor).is_err()
                    {
                        self.event_error(cx);
                        return;
                    }
                    self.target = reset.target;
                    if reset.hide {
                        self.close(window, cx);
                    }
                    cx.notify();
                }
            }
            Event::ResetFailed(id) => {
                if let Some(reset) = take_reset(&mut self.reset, id) {
                    self.invalidate_target();
                    self.error = Some("Could not reset the draft. Check your text.");
                    self.recovery = reset.unsent_text();
                    if !self.marked.is_empty() {
                        self.recovery.push_str(&std::mem::take(&mut self.marked));
                        self.marked_selection = 0..0;
                        window.notify_text_input_changed(&self.focus);
                    }
                    if reset.hide || !self.recovery.is_empty() {
                        self.show(window, cx);
                    }
                    cx.notify();
                }
            }
            Event::Error(message) => match self.pending.take() {
                Some(Pending::Snapshot(_, request)) => {
                    self.snapshot_failed(request, message, window, cx)
                }
                pending => {
                    self.error = Some(message);
                    if pending.is_some() {
                        self.invalidate_target();
                        self.show(window, cx);
                    }
                    cx.notify();
                }
            },
        }
    }

    fn confirm(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt = Some(prompt);
        if !window.is_window_active() {
            self.show(window, cx);
        }
    }

    fn snapshot_failed(
        &mut self,
        request: Request,
        message: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = Some(message);
        if request == Request::Quit {
            self.confirm(Prompt::Quit, window, cx);
        } else if matches!(request, Request::Wake(_)) {
            self.show(window, cx);
        }
        cx.notify();
    }

    fn finish(
        &mut self,
        id: u64,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(request) = take_snapshot(&mut self.pending, id) else {
            return;
        };
        match after_snapshot(request, &self.target.text, text) {
            AfterSnapshot::Quit => self.quit(window),
            AfterSnapshot::MissingDraft => {
                self.snapshot_failed(request, "Draft buffer is missing.", window, cx);
            }
            AfterSnapshot::Confirm(prompt) => self.confirm(prompt, window, cx),
            AfterSnapshot::Resume => self.show(window, cx),
            AfterSnapshot::Capture(source, text) => {
                // Read the selection before showing Composer takes focus from the source app.
                if let Some(target) = Target::capture(source) {
                    self.reset(Some(&text), target, false, window, cx);
                }
                self.show(window, cx);
            }
            AfterSnapshot::Copy { text, paste } => {
                if !self.target.copy(&text, cx) {
                    self.error = Some("Could not copy. Try again.");
                } else if paste && self.target.activate() {
                    self.pending = Some(Pending::Activation(id));
                    cx.spawn_in(window, async move |this, cx| {
                        // AppKit updates the frontmost application on a later run loop turn.
                        cx.background_executor()
                            .timer(Duration::from_millis(150))
                            .await;
                        let _ = this.update_in(cx, |popup, window, cx| {
                            let Some(owns_copy) =
                                complete_activation(&mut popup.pending, id, || {
                                    popup.target.paste_or_keep_copy()
                                })
                            else {
                                return;
                            };
                            popup.finish_copy(owns_copy, &text, window, cx);
                        });
                    })
                    .detach();
                } else {
                    self.finish_copy(self.target.owns_copy(), &text, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn finish_copy(
        &mut self,
        owns_copy: bool,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !owns_copy {
            self.invalidate_target();
            self.error = Some("Clipboard changed. Copy again to keep your draft.");
            self.show(window, cx);
        } else if cfg!(target_os = "macos") {
            self.invalidate_target();
            self.reset(Some(text), Target::clipboard(), true, window, cx);
        } else {
            self.quit(window);
        }
    }

    fn reset(
        &mut self,
        expected: Option<&str>,
        target: Target,
        hide: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        match editor.reset(expected, &target.text) {
            Ok(id) => self.reset = Some(Reset::new(id, target, hide)),
            Err(_) => {
                self.invalidate_target();
                self.event_error(cx);
                self.show(window, cx);
            }
        }
    }

    fn composing(&mut self, cx: &mut Context<Self>) -> bool {
        if self.marked.is_empty() {
            return false;
        }
        self.error = Some("Finish composing the text first.");
        cx.notify();
        true
    }

    fn request(&mut self, action: Request, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() || self.prompt.is_some() {
            cx.notify();
        }
        cancel_pending(&mut self.pending, &mut self.reset);
        self.prompt = None;
        if self.reset.is_some() || !self.recovery.is_empty() {
            if !window.is_window_active() {
                self.show(window, cx);
            }
            return;
        }
        if self.composing(cx) {
            return;
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        self.error = None;
        let Ok(id) = editor.snapshot() else {
            self.event_error(cx);
            return self.show(window, cx);
        };
        self.pending = Some(Pending::Snapshot(id, action));
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update_in(cx, |popup, window, cx| {
                if let Some(request) = take_snapshot(&mut popup.pending, id) {
                    popup.snapshot_failed(
                        request,
                        "Neovim is busy. Press Esc and try again.",
                        window,
                        cx,
                    );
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
        if !self.recovery.is_empty() {
            cx.stop_propagation();
            if event.is_held {
                return;
            }
            if key.key == "c" && key.modifiers == gpui::Modifiers::command() {
                if !self.target.copy(&self.recovery, cx) {
                    self.error = Some("Copy failed.");
                    return cx.notify();
                }
            } else if key.key != "escape" || key.modifiers.modified() {
                return;
            }
            self.recovery.clear();
            self.error = None;
            return cx.notify();
        }
        // Let AppKit compose printable input, including dead keys. Never send the raw
        // keystroke as well as the text committed by the input handler.
        if cfg!(target_os = "macos") && self.accepts_text_input(window, cx) && keys::printable(key)
        {
            return;
        }
        cx.stop_propagation();
        let inserting = self.reset.as_ref().map_or_else(
            || self.grid.inserting(),
            |reset| reset.target.text.is_empty(),
        );
        if event.is_held && (self.prompt.is_some() || (key.key == "q" && !inserting)) {
            return;
        }
        let action = keys::action(key, event.is_held, self.prompt.is_some());
        let was_pending = self.pending.is_some();
        if !begin_key(&action, &mut self.pending, &mut self.reset) {
            return;
        }
        let prompt = self.prompt.take();
        if was_pending || prompt.is_some() || self.error.is_some() {
            if self.editor.is_some() {
                self.error = None;
            }
            cx.notify();
        }
        let Some(editor) = &mut self.editor else {
            if matches!(action, Action::Close | Action::Request(Request::Quit)) || key.key == "q" {
                self.quit(window);
            }
            return;
        };
        let result = match action {
            Action::Close => return self.close(window, cx),
            Action::Input(input) => send_input(editor, self.reset.as_mut(), input),
            Action::PasteClipboard => {
                let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                    return;
                };
                send_input(editor, self.reset.as_mut(), Input::Paste(text))
            }
            Action::Ignore => return,
            Action::Confirm => {
                return match prompt {
                    Some(Prompt::Quit) => self.quit(window),
                    Some(Prompt::Discard(text)) => {
                        self.invalidate_target();
                        self.reset(text.as_deref(), Target::clipboard(), false, window, cx);
                    }
                    None => (),
                };
            }
            Action::Request(Request::Quit) => return self.request_quit(window, cx),
            Action::Request(request) => return self.request(request, window, cx),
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
        if self.prompt.is_some() || self.pending.is_some() || !self.recovery.is_empty() {
            return;
        }
        cancel_pending(&mut self.pending, &mut self.reset);
        if self.reset.is_some() {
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

    fn visible_grid(&self) -> Rc<Grid> {
        // Keep the input handler live for early keys and Esc during a blocked BufEnter.
        if self.reset.is_some() {
            Rc::default()
        } else {
            self.grid.clone()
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
        if !self.recovery.is_empty() {
            return footer
                .justify_center()
                .gap(px(7.))
                .when_some(self.error, |footer, message| footer.child(message))
                .child("⌘ C to copy unsent text or Esc to discard it.");
        }
        if let Some(prompt) = &self.prompt {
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
                .child(match prompt {
                    Prompt::Quit => "to discard all changes and quit",
                    Prompt::Discard(_) => "to discard this draft",
                })
                .when(self.error.is_none(), |footer| {
                    footer.child("or Esc to cancel")
                });
        }
        if self.reset.is_some() {
            return footer
                .justify_center()
                .child("Preparing draft. Press Esc to interrupt.");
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
        self.editor.is_some()
            && self.prompt.is_none()
            && self.recovery.is_empty()
            && accepts_text(self.reset.as_ref(), self.grid.accepts_text(), &self.marked)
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
        cancel_pending(&mut self.pending, &mut self.reset);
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
        if self.pending.is_some() {
            cx.notify();
        }
        cancel_pending(&mut self.pending, &mut self.reset);
        if !self.recovery.is_empty() || self.prompt.take().is_some() {
            cx.notify();
            return;
        }
        if let Some(editor) = &self.editor
            && let Some(text) = item.text()
            && send_input(editor, self.reset.as_mut(), Input::Paste(text)).is_err()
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
        // Check before clearing marked text: an IME commit can follow a mode change.
        if !self.accepts_text_input(window, cx) {
            return;
        }
        let Some(editor) = &self.editor else { return };
        let composing = !self.marked.is_empty();
        self.marked.clear();
        self.marked_selection = 0..0;
        cancel_pending(&mut self.pending, &mut self.reset);
        self.error = None;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
        if text.is_empty() {
            return;
        }
        let input =
            if !composing && text.chars().count() == 1 && !text.chars().any(char::is_control) {
                Input::Text(text.into())
            } else {
                Input::Paste(text.into())
            };
        if send_input(editor, self.reset.as_mut(), input).is_err() {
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
        Some(self.visible_grid().cursor_bounds(&self.layout))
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
        let grid = self.visible_grid();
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
        let root = div();
        #[cfg(target_os = "macos")]
        let root = root
            .on_action(cx.listener(|this, _: &keys::Hide, window, cx| this.close(window, cx)))
            .on_action(
                cx.listener(|this, _: &keys::CloseWindow, window, cx| this.close(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &keys::Quit, window, cx| this.request_quit(window, cx)),
            )
            .on_action(cx.listener(|this, _: &keys::DiscardDraft, window, cx| {
                this.request(Request::Discard, window, cx)
            }));
        root.track_focus(&self.focus)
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
    fn wake_captures_only_when_the_draft_still_matches_the_original() {
        for original in ["", "selected text"] {
            assert_eq!(
                after_snapshot(Request::Wake(42), original, Some(original.into())),
                AfterSnapshot::Capture(42, original.into())
            );
            assert_eq!(
                after_snapshot(Request::Wake(42), original, Some("edits".into())),
                AfterSnapshot::Resume
            );
        }
        assert_eq!(
            after_snapshot(Request::Wake(42), "selection", Some(String::new())),
            AfterSnapshot::Resume
        );
    }

    #[test]
    fn quit_checks_for_edits_and_discard_always_confirms_the_snapshot() {
        assert_eq!(
            after_snapshot(Request::Quit, "selection", Some("selection".into())),
            AfterSnapshot::Quit
        );
        assert_eq!(
            after_snapshot(Request::Quit, "selection", Some("edit".into())),
            AfterSnapshot::Confirm(Prompt::Quit)
        );
        for draft in ["selection", "edit"] {
            assert_eq!(
                after_snapshot(Request::Discard, "selection", Some(draft.into())),
                AfterSnapshot::Confirm(Prompt::Discard(Some(draft.into())))
            );
        }
    }

    #[test]
    fn only_discard_can_offer_to_replace_a_missing_draft() {
        for request in [
            Request::Copy,
            Request::Paste,
            Request::Wake(42),
            Request::Quit,
        ] {
            assert_eq!(
                after_snapshot(request, "", None),
                AfterSnapshot::MissingDraft
            );
        }
        assert_eq!(
            after_snapshot(Request::Discard, "", None),
            AfterSnapshot::Confirm(Prompt::Discard(None))
        );
    }

    fn reset_during_input(hook: &str) -> (String, String) {
        let (mut editor, events) = Editor::start("draft", None, 64, ROWS).unwrap();
        editor
            .input(&format!(
                ":nnoremap <LT>Esc> x<CR>:autocmd BufEnter * ++once {hook}<CR>"
            ))
            .unwrap();
        let id = editor.reset(Some("draft"), "").unwrap();
        let mut reset = Reset::new(id, Target::clipboard(), false);
        for input in [
            Input::Text("x".into()),
            Input::Key("<Esc>".into()),
            Input::Text("<".into()),
            Input::Paste("<Esc>あ".into()),
        ] {
            send_input(&editor, Some(&mut reset), input).unwrap();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut recovery = String::new();
        let mut snapshot = None;
        loop {
            assert!(std::time::Instant::now() < deadline, "Neovim stalled");
            match events.try_recv() {
                Ok(Event::ResetInterrupted) => reset.interrupted(),
                Ok(Event::ResetFailed(reply)) if reply == id => {
                    recovery = reset.unsent_text();
                    snapshot = Some(editor.snapshot().unwrap());
                }
                Ok(Event::Reset(reply)) if reply == id => {
                    reset.replay(&editor).unwrap();
                    snapshot = Some(editor.snapshot().unwrap());
                }
                Ok(Event::Text(reply, text)) if Some(reply) == snapshot => return (text, recovery),
                Ok(_) => (),
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }

    #[test]
    fn failed_reset_keeps_early_typing_off_the_restored_normal_buffer() {
        let (draft, recovery) = reset_during_input("sleep 1150m | throw 'failed'");
        assert_eq!(draft, "draft");
        assert_eq!(recovery, "x<<Esc>あ");
    }

    #[test]
    fn reset_interrupt_behind_hook_input_cannot_run_an_escape_mapping() {
        let (draft, _) = reset_during_input("call nvim_input('0') | sleep 1150m | throw 'failed'");
        assert_eq!(draft, "draft");
    }

    #[test]
    fn reset_interrupt_preserves_hook_input_in_order() {
        let (draft, _) =
            reset_during_input("call nvim_input('lrÀ') | sleep 1150m | throw 'failed'");
        assert_eq!(draft, "dÀaft");
    }

    #[test]
    fn blocked_reset_consumes_escape_then_replays_typing_and_paste_in_order() {
        let (draft, recovery) = reset_during_input("if getchar() != 27 | throw 'not Esc' | endif");
        assert_eq!(draft, "x<<Esc>あ");
        assert!(recovery.is_empty());
    }

    #[test]
    fn ime_uses_the_incoming_mode_and_finishes_marked_input_after_a_mode_change() {
        let mut reset = Reset::new(8, Target::clipboard(), false);
        assert!(accepts_text(Some(&reset), false, ""));
        reset.target.text = "selection".into();
        assert!(!accepts_text(Some(&reset), true, ""));
        assert!(accepts_text(Some(&reset), false, "あ"));
        assert!(accepts_text(None, false, "あ"));
        assert!(!accepts_text(None, false, ""));
    }

    #[test]
    fn repeated_finish_shortcuts_wait_for_reset_even_when_auto_hide_is_canceled() {
        let mut pending = None;
        let mut reset = Some(Reset::new(8, Target::clipboard(), true));
        for name in ["cmd-enter", "cmd-shift-enter"] {
            let key = gpui::Keystroke::parse(name).unwrap();
            for held in [true, false] {
                let action = keys::action(&key, held, false);
                assert!(!begin_key(&action, &mut pending, &mut reset));
                assert!(reset.as_ref().is_some_and(|reset| reset.hide));
            }
        }
        let escape = keys::action(&gpui::Keystroke::parse("escape").unwrap(), false, false);
        assert!(begin_key(&escape, &mut pending, &mut reset));
        assert!(reset.as_ref().is_some_and(|reset| !reset.hide));
        for request in [Request::Copy, Request::Paste] {
            let action = Action::Request(request);
            assert!(!begin_key(&action, &mut pending, &mut reset));
            assert!(begin_key(&action, &mut pending, &mut None));
        }
    }

    #[test]
    fn focus_loss_cancels_local_snapshots_but_keeps_wake_and_activation() {
        for request in [
            Request::Copy,
            Request::Paste,
            Request::Quit,
            Request::Discard,
        ] {
            let mut pending = Some(Pending::Snapshot(8, request));
            focus_lost(&mut pending);
            assert_eq!(take_snapshot(&mut pending, 8), None);
        }
        for request in [
            Pending::Snapshot(8, Request::Wake(42)),
            Pending::Activation(8),
        ] {
            let mut pending = Some(request);
            focus_lost(&mut pending);
            assert_eq!(pending, Some(request));
        }
    }

    #[test]
    fn delayed_normal_q_does_not_close_over_a_newer_request() {
        for request in [Request::Quit, Request::Wake(42), Request::Copy] {
            assert!(!should_close_on_q(
                Some(Pending::Snapshot(8, request)),
                None
            ));
        }
        assert!(!should_close_on_q(Some(Pending::Activation(8)), None));
        assert!(!should_close_on_q(None, Some(&Prompt::Quit)));
        assert!(should_close_on_q(None, None));
    }

    #[test]
    fn new_input_cancels_capture_and_auto_hide_but_keeps_the_queued_reset() {
        let mut pending = Some(Pending::Snapshot(6, Request::Wake(42)));
        cancel_pending(&mut pending, &mut None);
        assert_eq!(take_snapshot(&mut pending, 6), None);

        let mut reset = Some(Reset::new(8, Target::clipboard(), true));
        cancel_pending(&mut pending, &mut reset);
        assert!(take_reset(&mut reset, 4).is_none());
        assert!(!take_reset(&mut reset, 8).unwrap().hide);
        assert!(take_reset(&mut reset, 8).is_none());
    }

    #[test]
    fn canceled_quit_and_stale_timeout_cannot_complete_a_new_request() {
        let mut pending = Some(Pending::Snapshot(4, Request::Quit));
        assert!(begin_key(&Action::Ignore, &mut pending, &mut None));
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
