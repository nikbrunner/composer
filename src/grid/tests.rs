use super::*;
use crate::editor::{Editor, Event};
use async_channel::Receiver;
use std::{
    thread,
    time::{Duration, Instant},
};

struct Session {
    editor: Editor,
    events: Receiver<Event>,
    grid: Grid,
}

impl Session {
    fn new(text: &str) -> Self {
        let (editor, events) = Editor::start(text, None, 64, ROWS).unwrap();
        let mut session = Self {
            editor,
            events,
            grid: Grid::default(),
        };
        session.until(|_, event| matches!(event, Event::Ready));
        session.until(|grid, _| {
            if text.is_empty() {
                grid.inserting()
            } else {
                grid.mode == "normal"
            }
        });
        session
    }

    fn until(&mut self, done: impl Fn(&Grid, &Event) -> bool) -> Event {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(
                Instant::now() < deadline && !self.events.is_closed(),
                "Neovim stalled in {:?}: {:?}",
                self.grid.mode,
                self.screen()
            );
            let Ok(event) = self.events.try_recv() else {
                thread::sleep(Duration::from_millis(1));
                continue;
            };
            if let Event::Redraw(events) = &event {
                self.grid.redraw(events);
            }
            if done(&self.grid, &event) {
                return event;
            }
            assert!(
                !matches!(
                    event,
                    Event::Quit
                        | Event::OtherBufferModified(_)
                        | Event::Error(_)
                        | Event::StartupFailed(_)
                ),
                "unexpected quit or RPC failure: {:?}",
                self.screen()
            );
        }
    }

    fn screen(&self) -> Vec<String> {
        self.grid
            .cells
            .iter()
            .map(|row| {
                row.iter()
                    .map(|c| c.text.as_ref())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    fn text(&mut self) -> String {
        let id = self.editor.snapshot().unwrap();
        let Event::Text(_, text) =
            self.until(|_, event| matches!(event, Event::Text(reply, _) if *reply == id))
        else {
            unreachable!()
        };
        text
    }
}

#[cfg(unix)]
#[test]
fn dropping_the_editor_removes_neovims_socket() {
    use std::os::unix::fs::FileTypeExt;

    let mut session = Session::new("draft");
    session
        .editor
        .input(":call setline(1, v:servername)<CR>")
        .unwrap();
    let socket = std::path::PathBuf::from(session.text());
    assert!(socket.metadata().unwrap().file_type().is_socket());
    drop(session);
    assert!(!socket.try_exists().unwrap(), "leaked {}", socket.display());
}

#[test]
fn explicit_config_loads_instead_of_the_builtin_theme() {
    let config = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/grid/test_config.lua");
    let (editor, events) = Editor::start("Hello", Some(&config), 64, ROWS).unwrap();
    let mut session = Session {
        editor,
        events,
        grid: Grid::default(),
    };
    session.until(|_, event| matches!(event, Event::Ready));
    session.editor.input("Q").unwrap();
    assert_eq!(session.text(), "Hello!");
    assert_ne!(session.grid.background, 0x351b23);
    session.editor.input("q").unwrap();
    session.until(|_, event| matches!(event, Event::Quit));
}

#[test]
fn delayed_config_preserves_early_paste_and_snapshot_order() {
    let config = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/grid/test_config.lua");
    let (editor, events) = Editor::start("", Some(&config), 64, ROWS).unwrap();
    editor.paste("q<CR>:q!\n🚲").unwrap();
    editor.input("!").unwrap();
    let mut session = Session {
        editor,
        events,
        grid: Grid::default(),
    };
    assert_eq!(session.text(), "q<CR>:q!\n🚲!");
}

#[test]
fn failed_or_blocked_startup_drops_queued_input_and_disables_editing() {
    for (fixture, reason) in [
        ("test_failed.lua", "set up"),
        ("test_blocked.lua", "timed out"),
    ] {
        let config = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/grid")
            .join(fixture);
        let (mut editor, events) = Editor::start("", Some(&config), 64, ROWS).unwrap();
        let _ = editor.input("early input");
        let deadline = Instant::now() + crate::editor::STARTUP_TIMEOUT + Duration::from_secs(1);
        loop {
            assert!(Instant::now() < deadline, "no startup error from {fixture}");
            match events.try_recv() {
                Ok(Event::StartupFailed(message)) => {
                    assert!(message.contains(reason), "{message}");
                    break;
                }
                Ok(Event::Redraw(_)) => {}
                Err(async_channel::TryRecvError::Empty) => thread::sleep(Duration::from_millis(5)),
                _ => panic!("expected a terminal startup error from {fixture}"),
            }
        }
        assert!(editor.input("late input").is_err());
        assert!(editor.snapshot().is_err());
    }
}

#[test]
fn snapshots_read_the_draft_after_new_and_help() {
    let mut session = Session::new("");
    session.editor.input("my draft<Esc>:new<CR>").unwrap();
    assert_eq!(session.text(), "my draft");
    session.editor.input(":help<CR>").unwrap();
    assert_eq!(session.text(), "my draft");
}

#[test]
fn snapshots_block_on_unsaved_edits_in_visible_and_hidden_buffers_until_undo() {
    let mut session = Session::new("draft");
    for input in [":new<CR>iunsaved<Esc>", ":hide<CR>"] {
        session.editor.input(input).unwrap();
        let id = session.editor.snapshot().unwrap();
        let reply = session
            .until(|_, event| matches!(event, Event::Text(..) | Event::OtherBufferModified(_)));
        assert!(matches!(reply, Event::OtherBufferModified(reply_id) if reply_id == id));
    }
    session.editor.input(":blast<CR>u").unwrap();
    assert_eq!(session.text(), "draft");
}

#[test]
fn editing_another_file_cannot_repurpose_an_untouched_blank_draft() {
    let mut session = Session::new("");
    session
        .editor
        .input("<Esc>:edit src/grid/test_config.lua<CR>")
        .unwrap();
    session.until(|grid, _| grid.cells[0][0].text.as_ref() == "v");
    session.editor.snapshot().unwrap();
    session.until(|_, event| matches!(event, Event::Error(_)));
}

#[test]
fn replace_cursor_is_horizontal_and_insert_cursor_is_vertical() {
    let mut session = Session::new("abc");
    session.editor.input("R").unwrap();
    session.until(|grid, _| grid.mode.starts_with("replace"));
    let replace = session.grid.caret(10.).size;
    assert!(replace.width > replace.height);
    session.editor.input("<Esc>i").unwrap();
    session.until(|grid, _| grid.mode.starts_with("insert"));
    let insert = session.grid.caret(10.).size;
    assert!(insert.width < insert.height);
}

#[test]
fn missing_draft_is_not_a_blank_snapshot() {
    let mut session = Session::new("keep me");
    session.editor.input(":bwipeout!<CR>").unwrap();
    session.editor.snapshot().unwrap();
    session.until(|_, event| matches!(event, Event::Error(_)));
}

#[test]
fn rejected_paste_is_reported() {
    let mut session = Session::new("original");
    session
        .editor
        .input(":lua vim.paste = function() return false end<CR>")
        .unwrap();
    assert_eq!(session.text(), "original");
    session.editor.paste("<Esc>:q!").unwrap();
    session.until(|_, event| matches!(event, Event::Error(message) if message.contains("paste")));
    assert_eq!(session.text(), "original");
}

#[test]
fn paste_during_a_partial_command_cannot_run_after_escape() {
    let mut session = Session::new("original");
    session.editor.input("f").unwrap();
    session.editor.paste("unexpected").unwrap();
    session.until(
        |_, event| matches!(event, Event::Error(message) if message.contains("Paste blocked")),
    );
    session.editor.input("<Esc>A").unwrap();
    session.until(|grid, _| grid.inserting());
    session.editor.paste("!").unwrap();
    assert_eq!(session.text(), "original!");
}

#[test]
fn slow_paste_waits_for_a_reply_and_escape_can_interrupt_without_replay() {
    let mut session = Session::new("original");
    session.editor.input(":lua local paste = vim.paste; vim.paste = function(...) vim.fn.getchar(); return paste(...) end<CR>A").unwrap();
    session.until(|grid, _| grid.inserting());
    session.editor.paste("!").unwrap();
    session.until(|_, event| matches!(event, Event::Pasting(true)));
    session.editor.paste("!").unwrap();
    session.until(|_, event| matches!(event, Event::Error(message) if message.contains("Skipped")));
    session.editor.input("<Esc>").unwrap();
    session.until(|_, event| matches!(event, Event::Pasting(false)));
    assert_eq!(session.text(), "original!");
}

#[test]
fn repeated_getchar_can_be_interrupted_while_snapshot_is_deferred() {
    let mut session = Session::new("before");
    session
        .editor
        .input(":lua vim.fn.getchar(); vim.fn.getchar()<CR>")
        .unwrap();
    thread::sleep(Duration::from_millis(30));
    let canceled = session.editor.snapshot().unwrap();
    thread::sleep(Duration::from_millis(30));
    session.editor.input("<Esc>").unwrap();
    session.until(|_, event| matches!(event, Event::Text(id, _) if *id == canceled));
    session.editor.input("<Esc>A").unwrap();
    session.until(|grid, _| grid.inserting());
    session.editor.input("!<Esc>").unwrap();
    let after = session.text();
    assert_eq!(after, "before!", "{:?}", session.screen());
}

#[test]
fn input_retries_the_unaccepted_suffix_before_later_keys() {
    let mut session = Session::new("");
    let long = "abcdefghij".repeat(2200);
    session.editor.input(&long).unwrap();
    session.editor.input("!").unwrap();
    let text = session.text();
    assert_eq!(text.len(), long.len() + 1);
    assert_eq!(text, format!("{long}!"));
}

#[test]
fn mouse_moves_the_cursor_and_drag_selects_text() {
    let mut session = Session::new("zero\none two\nthree");
    session.editor.mouse("left", "press", 1, 0).unwrap();
    session.until(|grid, _| grid.cursor == (1, 0));
    session.editor.mouse("left", "drag", 1, 2).unwrap();
    session.until(|grid, _| grid.mode == "visual" && grid.cursor == (1, 2));
    session.editor.mouse("left", "release", 1, 2).unwrap();
    session.editor.input("d").unwrap();
    assert_eq!(session.text(), "zero\n two\nthree");
}

#[test]
fn first_keystrokes_during_startup_reach_the_blank_buffer() {
    let (editor, events) = Editor::start("", None, 64, ROWS).unwrap();
    editor.input("quick").unwrap();
    let mut session = Session {
        editor,
        events,
        grid: Grid::default(),
    };
    session.until(|_, event| matches!(event, Event::Ready));
    session.until(|grid, _| grid.inserting());
    assert_eq!(session.text(), "quick");
}

#[test]
fn blank_starts_in_insert_and_paste_is_literal() {
    let mut session = Session::new("");
    session.editor.input("q<LT>Esc><CR>λ").unwrap();
    assert_eq!(session.text(), "q<Esc>\nλ");
    session.editor.paste("<Esc>:q!\n']]\n🚲").unwrap();
    assert_eq!(session.text(), "q<Esc>\nλ<Esc>:q!\n']]\n🚲");
    session.editor.input("<Esc>q").unwrap();
    session.until(|_, event| matches!(event, Event::Quit));
    let Session { editor, events, .. } = session;
    drop(editor);
    while events.recv_blocking().is_ok() {}
}

#[test]
fn selection_is_data_and_normal_q_is_not_a_literal_argument() {
    let seed = "abcq\n']] ; vim.cmd('q!') --\nvim: set number:\n<Esc>\n";
    let mut session = Session::new(seed);
    assert_eq!(session.text(), seed);
    assert_eq!(session.screen()[0], "abcq");
    session.editor.input("fqrX0rq").unwrap();
    assert_eq!(session.text(), seed.replacen("abcq", "qbcX", 1));
    session.editor.input(":s/q/qq/<CR>").unwrap();
    assert_eq!(session.text(), seed.replacen("abcq", "qqbcX", 1));
    session.editor.input("q").unwrap();
    session.until(|_, event| matches!(event, Event::Quit));
}

#[test]
fn default_config_disables_persistent_editor_state() {
    let mut session = Session::new("draft");
    session
        .editor
        .input(":echo &swapfile &undofile &backup &writebackup &modeline &shadafile<CR>")
        .unwrap();
    session.until(|grid, _| grid.cells.iter().any(|row| row[0].text.as_ref() == "0"));
    assert!(session.screen().contains(&"0 0 0 0 0 NONE".to_owned()));
}

#[test]
fn snapshot_returns_while_neovim_waits_for_an_argument() {
    let mut session = Session::new("abcq");
    session.editor.input("f").unwrap();
    thread::sleep(Duration::from_millis(30));
    assert_eq!(session.text(), "abcq");
}

#[test]
fn undo_restores_the_original_selection_and_quit_works_when_clean() {
    let mut session = Session::new("again");
    session.editor.input("x").unwrap();
    assert_eq!(session.text(), "gain");
    session.editor.input("u").unwrap();
    assert_eq!(session.text(), "again");
    session.editor.input("q").unwrap();
    session.until(|_, event| matches!(event, Event::Quit));
}

#[test]
fn redraw_renders_the_theme_visual_selection_and_scrolling() {
    let seed = format!(
        "# Ride\n- **32 km**\n{}",
        (1..=30)
            .map(|i| format!("Line {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let mut session = Session::new(&seed);
    assert_eq!(session.grid.background, 0x351b23);
    let grid = &session.grid;
    assert_eq!(
        grid.highlights[&grid.cells[0][2].highlight].foreground,
        Some(0xd49bb2)
    );
    assert_eq!(
        grid.highlights[&grid.cells[1][3].highlight].foreground,
        Some(0x8cb6c5)
    );
    session.editor.input("vll").unwrap();
    session.until(|grid, _| grid.mode == "visual" && grid.cursor == (0, 2));
    let grid = &session.grid;
    assert_eq!(
        grid.highlights[&grid.cells[0][1].highlight].background,
        Some(0x714459)
    );
    session.editor.input("<Esc><C-e>").unwrap();
    session.until(|grid, _| grid.cells[0][0].text.as_ref() == "-");
    assert_eq!(session.screen()[1], "Line 1");
    session.editor.input("<C-y>").unwrap();
    session.until(|grid, _| grid.cells[0][0].text.as_ref() == "#");
    assert_eq!(session.screen()[1], "- **32 km**");
}
