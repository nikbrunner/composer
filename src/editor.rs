use anyhow::{Context, Result, ensure};
use async_channel::Receiver;
use rmpv::Value;
use std::{
    collections::VecDeque,
    io::{BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Stdio},
    sync::{Arc, Weak, mpsc},
    thread,
    time::{Duration, Instant},
};

pub enum Event {
    Redraw(Value),
    Ready,
    StartupFailed(&'static str),
    Pasting(bool),
    Quit,
    Text(u64, String),
    MissingDraft(u64),
    OtherBufferModified(u64),
    Reset(u64),
    ResetFailed(u64),
    ResetInterrupted,
    Error(&'static str),
}

// After startup, odd IDs belong to the writer, even IDs identify UI requests.
const FIRST_REQUEST: u64 = 4;
// Even IDs never identify writer replies. This one carries Neovim's own RPC request ID.
const RESET_FINISHED: u64 = 2;
pub const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
type Reply = (u64, Value);

fn snapshot(id: u64, result: &Value) -> Event {
    match result.as_str() {
        Some("missing_draft") => return Event::MissingDraft(id),
        Some("other_buffer_modified") => return Event::OtherBufferModified(id),
        _ => {}
    }
    let lines = result
        .as_array()
        .filter(|lines| !lines.is_empty())
        .and_then(|lines| lines.iter().map(Value::as_str).collect::<Option<Vec<_>>>());
    match lines {
        Some(lines) => Event::Text(id, lines.join("\n")),
        None => Event::Error("Could not read the draft buffer."),
    }
}

fn decode(message: Value, replies: &mpsc::Sender<Reply>) -> Option<Event> {
    let Value::Array(mut message) = message else {
        return None;
    };
    match message.as_slice() {
        [kind, id, method, _]
            if kind.as_u64() == Some(0) && method.as_str() == Some("draft.reset_finished") =>
        {
            let _ = replies.send((RESET_FINISHED, id.clone()));
            None
        }
        [kind, id, error, result] if kind.as_u64() == Some(1) => {
            let id = id.as_u64()?;
            if id > 2 && id % 2 == 1 {
                let _ = replies.send((
                    id,
                    if error.is_nil() {
                        result.clone()
                    } else {
                        Value::Nil
                    },
                ));
                return None;
            }
            if !error.is_nil() {
                return Some(Event::Error("Neovim could not complete the request."));
            }
            (id >= FIRST_REQUEST).then(|| snapshot(id, result))
        }
        [kind, method, args] if kind.as_u64() == Some(2) => match method.as_str()? {
            "redraw" => Some(Event::Redraw(message.pop()?)),
            "draft.ready" => {
                let _ = replies.send((0, args[0].clone()));
                Some(Event::Ready)
            }
            "draft.quit" => Some(Event::Quit),
            "draft.failed" => {
                let _ = replies.send((0, args[0].clone()));
                Some(Event::Error("Could not set up the draft buffer."))
            }
            "nvim_error_event" => Some(Event::Error("Neovim could not complete the request.")),
            _ => None,
        },
        _ => None,
    }
}

enum Command {
    Input(String),
    Paste(String),
    Mouse(Vec<Value>),
    Snapshot(u64),
    Reset(u64, Option<String>, String),
    InterruptReset,
}

fn draft_args(args: Vec<Value>) -> Vec<Value> {
    vec![include_str!("draft.lua").into(), Value::Array(args)]
}

struct Writer {
    defaults: bool,
    input: Weak<ChildStdin>,
    replies: mpsc::Receiver<Reply>,
    request_id: u64,
    queue: mpsc::Receiver<Command>,
    deferred: VecDeque<Command>,
    events: async_channel::WeakSender<Event>,
}

impl Writer {
    fn send(&mut self, id: Option<u64>, method: &str, args: Vec<Value>) -> Result<()> {
        let mut message = match id {
            Some(id) => vec![0.into(), id.into()],
            None => vec![2.into()],
        };
        message.extend([method.into(), Value::Array(args)]);
        self.write(message)
    }

    fn write(&self, message: Vec<Value>) -> Result<()> {
        let mut bytes = Vec::new();
        rmpv::encode::write_value(&mut bytes, &Value::Array(message))?;
        let input = self.input.upgrade().context("Neovim is closing")?;
        input.as_ref().write_all(&bytes)?;
        Ok(())
    }

    fn notify(&self, event: Event) {
        if let Some(sender) = self.events.upgrade() {
            let _ = sender.send_blocking(event);
        }
    }

    fn begin(&mut self, method: &str, args: Vec<Value>) -> Result<()> {
        self.request_id += 2;
        self.send(Some(self.request_id), method, args)
    }

    fn request(&mut self, method: &str, args: Vec<Value>) -> Result<Value> {
        self.begin(method, args)?;
        Ok(self.reply(Duration::from_secs(1))?)
    }

    fn reply(&self, timeout: Duration) -> Result<Value, mpsc::RecvTimeoutError> {
        loop {
            let (id, value) = self.replies.recv_timeout(timeout)?;
            if id == self.request_id {
                return Ok(value);
            }
        }
    }

    fn keys(&mut self, mut keys: &str) -> Result<()> {
        let mut retries = 0;
        while !keys.is_empty() {
            let accepted = self
                .request("nvim_input", vec![keys.into()])?
                .as_u64()
                .context("missing input count")? as usize;
            if accepted == 0 {
                retries += 1;
                ensure!(retries <= 10, "input buffer full");
                thread::sleep(Duration::from_millis(5));
            } else {
                keys = keys.get(accepted..).context("invalid input count")?;
                retries = 0;
            }
        }
        Ok(())
    }

    fn blocking(&mut self) -> Result<bool> {
        self.request("nvim_get_mode", vec![])?["blocking"]
            .as_bool()
            .context("missing mode")
    }

    fn paste(&mut self, text: String) -> Result<()> {
        if self.blocking()? {
            self.notify(Event::Error("Paste blocked. Press Esc and try again."));
            return Ok(());
        }
        self.begin("nvim_paste", vec![text.into(), true.into(), (-1).into()])?;
        ensure!(
            self.wait_for_change(true)?.as_bool() == Some(true),
            "paste rejected"
        );
        Ok(())
    }

    // A slow paste or reset can still change the buffer. Wait for its actual reply,
    // but let Esc reach a config hook that is waiting for input.
    fn wait_for_change(&mut self, pasting: bool) -> Result<Value> {
        let mut slow = false;
        let mut interrupts = 0;
        let mut timeout = Duration::from_secs(1);
        let result = loop {
            match self.replies.recv_timeout(timeout) {
                Ok((id, value)) if id == self.request_id => break Ok(value),
                Ok((RESET_FINISHED, id)) if !pasting => {
                    // The acknowledgement follows every Esc on the same pipe. Don't send
                    // any more once Lua starts cleaning up leftover interrupts.
                    self.write(vec![1.into(), id, Value::Nil, interrupts.into()])?;
                    break self.reply(Duration::MAX);
                }
                Ok(_) => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if pasting && !slow {
                        self.notify(Event::Pasting(true));
                    }
                    slow = true;
                    interrupts += self.drain_while_busy(pasting, true)?;
                    timeout = Duration::from_millis(20);
                }
                Err(error) => break Err(error),
            }
        };
        if pasting && slow {
            // Reject retries queued immediately before the reply as well.
            self.drain_while_busy(pasting, false)?;
            self.notify(Event::Pasting(false));
        }
        Ok(result?)
    }

    fn drain_while_busy(&mut self, pasting: bool, allow_interrupt: bool) -> Result<usize> {
        let mut interrupts = 0;
        while let Ok(command) = self.queue.try_recv() {
            match command {
                Command::InterruptReset if !pasting => {
                    self.send(None, "nvim_input", vec!["<Esc>".into()])?;
                    self.notify(Event::ResetInterrupted);
                    interrupts += 1;
                }
                Command::Input(keys) if allow_interrupt && keys == "<Esc>" => {
                    self.send(None, "nvim_input", vec![keys.into()])?;
                    interrupts += 1;
                }
                Command::Paste(_) if pasting => {
                    self.notify(Event::Error("Skipped another paste while Neovim was busy."))
                }
                other => self.deferred.push_back(other),
            }
        }
        Ok(interrupts)
    }

    fn run(&mut self, command: Command, draft: &mut u64) -> Result<()> {
        match command {
            // The popup replays Esc in order after success if no hook consumed it.
            Command::InterruptReset => Ok(()),
            Command::Input(keys) => self.keys(&keys),
            Command::Paste(text) => self.paste(text),
            Command::Mouse(args) => self.send(None, "nvim_input_mouse", args),
            Command::Snapshot(id) => {
                // A partial command such as `f` blocks all deferred RPC calls.
                if self.blocking()? {
                    self.keys("<Esc>")?;
                }
                self.send(
                    Some(id),
                    "nvim_exec_lua",
                    draft_args(vec!["snapshot".into(), (*draft).into()]),
                )
            }
            Command::Reset(id, expected, text) => {
                ensure!(!self.blocking()?, "Neovim is busy");
                let args = draft_args(vec![
                    "reset".into(),
                    (*draft).into(),
                    expected.map_or(false.into(), Value::from),
                    text.into(),
                    self.defaults.into(),
                ]);
                self.begin("nvim_exec_lua", args)?;
                let result = self.wait_for_change(false)?;
                *draft = result.as_u64().context("draft reset failed")?;
                self.notify(Event::Reset(id));
                Ok(())
            }
        }
    }
}

pub struct Editor {
    child: Child,
    input: Option<Arc<ChildStdin>>,
    commands: mpsc::Sender<Command>,
    next_request: u64,
}

impl Drop for Editor {
    fn drop(&mut self) {
        // EOF lets --embed remove its socket even when the writer is waiting for a reply.
        self.input.take();
        let deadline = Instant::now() + Duration::from_millis(100);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(1)),
                _ => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn nvim() -> std::process::Command {
    let mut command = std::process::Command::new("nvim");
    #[cfg(target_os = "macos")]
    {
        use std::{env, path::PathBuf};
        // Finder and launchers can have a PATH containing only Apple's tools.
        let mut paths: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .filter(|p| p.is_absolute())
            .collect();
        if let Some(home) = env::home_dir() {
            paths.push(home.join(".local/share/bob/nvim-bin"));
            paths.push(home.join(".local/bin"));
        }
        paths.extend([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ]);
        if let Ok(path) = env::join_paths(paths) {
            command.env("PATH", path);
        }
    }
    command.args(["--embed", "-n", "-i", "NONE", "-u"]);
    command
}

impl Editor {
    pub fn start(
        text: &str,
        config: Option<&Path>,
        columns: usize,
        rows: usize,
    ) -> Result<(Self, Receiver<Event>)> {
        let mut child = nvim()
            .arg(config.unwrap_or(Path::new("NONE")))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("could not start nvim")?;
        let input = Arc::new(child.stdin.take().unwrap());
        let writer_input = Arc::downgrade(&input);
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (commands, queue) = mpsc::channel();
        let editor = Self {
            child,
            input: Some(input),
            commands,
            next_request: FIRST_REQUEST,
        };
        let (sender, events) = async_channel::unbounded();
        let (replies, fast) = mpsc::channel();
        let startup = sender.clone();
        let errors = sender.downgrade();
        thread::Builder::new()
            .name("nvim-rpc".into())
            .spawn(move || {
                let mut starting = true;
                while let Ok(message) = rmpv::decode::read_value(&mut output) {
                    let Some(event) = decode(message, &replies) else {
                        continue;
                    };
                    // Dropping the reply channel wakes the writer on setup errors and early exit.
                    if starting && matches!(event, Event::Error(_)) {
                        break;
                    }
                    if matches!(event, Event::Ready) {
                        starting = false;
                    }
                    if sender.send_blocking(event).is_err() {
                        break;
                    }
                }
            })?;
        let mut writer = Writer {
            defaults: config.is_none(),
            input: writer_input,
            replies: fast,
            request_id: 1,
            queue,
            deferred: VecDeque::new(),
            events: errors,
        };
        writer.send(
            Some(1),
            "nvim_exec_lua",
            draft_args(vec!["start".into(), text.into(), writer.defaults.into()]),
        )?;
        let options = Value::Map(vec![
            ("ext_linegrid".into(), true.into()),
            ("rgb".into(), true.into()),
        ]);
        writer.send(
            Some(2),
            "nvim_ui_attach",
            vec![columns.into(), rows.into(), options],
        )?;
        thread::Builder::new()
            .name("nvim-input".into())
            .spawn(move || {
                // Queue every keystroke, paste and finish request until VimEnter creates our buffer.
                let ready = writer.replies.recv_timeout(STARTUP_TIMEOUT);
                let Some(mut draft) = ready
                    .as_ref()
                    .ok()
                    .and_then(|(_, v)| v.as_u64())
                    .filter(|id| *id != 0)
                else {
                    drop(writer);
                    let message = match ready {
                        Ok((_, reason)) if reason.as_str() == Some("unsupported_version") => {
                            "Composer requires Neovim 0.13 or newer. Press q to close."
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            "Neovim startup timed out. Check your config. Press q to close."
                        }
                        _ => "Could not set up the draft buffer. Press q to close.",
                    };
                    let _ = startup.send_blocking(Event::StartupFailed(message));
                    return;
                };
                drop(startup);
                while let Some(command) = writer
                    .deferred
                    .pop_front()
                    .or_else(|| writer.queue.recv().ok())
                {
                    let error = match command {
                        Command::Reset(id, ..) => Event::ResetFailed(id),
                        Command::Paste(_) => {
                            Event::Error("Neovim did not confirm the paste. Check your text.")
                        }
                        _ => Event::Error("Neovim did not accept all input. Check your text."),
                    };
                    if writer.run(command, &mut draft).is_err() {
                        writer.notify(error);
                    }
                }
            })?;
        Ok((editor, events))
    }

    pub fn interrupt_reset(&self) -> Result<()> {
        self.commands.send(Command::InterruptReset)?;
        Ok(())
    }

    pub fn input(&self, keys: &str) -> Result<()> {
        self.commands.send(Command::Input(keys.to_owned()))?;
        Ok(())
    }

    pub fn paste(&self, text: &str) -> Result<()> {
        self.commands.send(Command::Paste(text.to_owned()))?;
        Ok(())
    }

    pub fn mouse(&self, button: &str, action: &str, row: usize, column: usize) -> Result<()> {
        self.commands.send(Command::Mouse(vec![
            button.into(),
            action.into(),
            "".into(),
            0.into(),
            row.into(),
            column.into(),
        ]))?;
        Ok(())
    }

    pub fn snapshot(&mut self) -> Result<u64> {
        let id = self.next_request;
        self.next_request += 2;
        self.commands.send(Command::Snapshot(id))?;
        Ok(id)
    }

    pub fn reset(&mut self, expected: Option<&str>, text: &str) -> Result<u64> {
        let id = self.next_request;
        self.next_request += 2;
        self.commands.send(Command::Reset(
            id,
            expected.map(str::to_owned),
            text.to_owned(),
        ))?;
        Ok(id)
    }
}
