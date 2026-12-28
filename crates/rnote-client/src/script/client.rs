use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rnote_core::CustomBlockOutput;
use rnote_core::plot::Drawing;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{mpsc, oneshot};

use super::theme::ThemeCall;
use super::types::{
    DailyNoteSpec, ExtError, ExtUiCommand, PointerEvent, Proposal, ProposedFile, Saved,
    SurfaceKind, UiNode, Verdict,
};
use super::wire::{
    Call, CanvasAct, CanvasEvent, ConfigAnswer, ConfigChange, DrawAsk, FromScript, ScriptState,
    SkinAsk, ToScript,
};

/// Buffer capacity kept between lines, so one large plot does not pin its memory.
const KEEP_BUF: usize = 64 * 1024;

/// What the scripts tell the window with no question before it.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptEvent {
    State(Box<ScriptState>),
    Revoked,
    Ui(ExtUiCommand),
    Canvas { run: u64, event: CanvasEvent },
}

/// Who waits for which answer; `None` once the connection ended, when no answer comes.
#[derive(Debug)]
struct Waits<T>(Mutex<Option<HashMap<u64, oneshot::Sender<T>>>>);

impl<T> Default for Waits<T> {
    fn default() -> Self {
        Self(Mutex::new(Some(HashMap::new())))
    }
}

impl<T> Waits<T> {
    fn add(&self, id: u64) -> oneshot::Receiver<T> {
        let (send, answer) = oneshot::channel();
        if let Some(waits) = self.0.lock().unwrap().as_mut() {
            waits.insert(id, send);
        }
        answer
    }

    fn answer(&self, id: u64, value: T) {
        let wait = self.0.lock().unwrap().as_mut().and_then(|w| w.remove(&id));
        if let Some(wait) = wait {
            let _ = wait.send(value);
        }
    }

    fn end(&self) {
        self.0.lock().unwrap().take();
    }
}

#[derive(Debug, Default)]
struct Waiting {
    next: AtomicU64,
    calls: Waits<Result<Value, ExtError>>,
    draws: Waits<Option<Drawing>>,
}

/// The connection of one window to the scripts of its vault. The last clone closes it.
#[derive(Debug, Clone)]
pub struct Script {
    send: mpsc::UnboundedSender<ToScript>,
    waiting: Arc<Waiting>,
}

fn gone() -> ExtError {
    ExtError::Host("the scripts of this vault stopped".into())
}

/// The next line as `T`; `None` at the end of the stream.
pub async fn read_line<T: DeserializeOwned>(
    from: &mut BufReader<OwnedReadHalf>,
    line: &mut Vec<u8>,
) -> io::Result<Option<T>> {
    line.clear();
    line.shrink_to(KEEP_BUF);
    if from.read_until(b'\n', line).await? == 0 {
        return Ok(None);
    }
    serde_json::from_slice(line)
        .map(Some)
        .map_err(io::Error::other)
}

/// Writes what `lines` gives until its senders are gone.
pub async fn write_lines<T: Serialize>(
    mut to: OwnedWriteHalf,
    mut lines: mpsc::UnboundedReceiver<T>,
) -> io::Result<()> {
    let mut buf = Vec::new();
    while let Some(line) = lines.recv().await {
        write_line(&mut to, &mut buf, &line).await?;
    }
    Ok(())
}

/// Writes one script message with the same framing in both directions.
pub async fn write_line<T: Serialize>(
    to: &mut OwnedWriteHalf,
    buf: &mut Vec<u8>,
    line: &T,
) -> io::Result<()> {
    buf.clear();
    buf.shrink_to(KEEP_BUF);
    serde_json::to_writer(&mut *buf, line).map_err(io::Error::other)?;
    buf.push(b'\n');
    to.write_all(buf).await
}

impl Script {
    /// Connects to the socket that the engine gave. The program must run as this user.
    pub async fn connect(
        socket: &Path,
    ) -> io::Result<(Script, mpsc::UnboundedReceiver<ScriptEvent>)> {
        let stream = UnixStream::connect(socket).await?;
        if stream.peer_cred()?.uid() != unsafe { libc::geteuid() } {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the script socket belongs to another user",
            ));
        }
        Ok(Self::open(stream))
    }

    /// Takes a connected stream. The events end when the program closes it.
    pub fn open(stream: UnixStream) -> (Script, mpsc::UnboundedReceiver<ScriptEvent>) {
        let (read, write) = stream.into_split();
        let (send, lines) = mpsc::unbounded_channel();
        let (events, received) = mpsc::unbounded_channel();
        tokio::spawn(write_lines(write, lines));
        let waiting = Arc::new(Waiting::default());
        let answers = waiting.clone();
        tokio::spawn(async move {
            let mut read = BufReader::new(read);
            let mut line = Vec::new();
            loop {
                match read_line(&mut read, &mut line).await {
                    Ok(Some(told)) => answers.take(told, &events),
                    Ok(None) => break,
                    Err(e) => {
                        eprintln!("rnote: scripts: {e}");
                        break;
                    }
                }
            }
            answers.calls.end();
            answers.draws.end();
        });
        (Script { send, waiting }, received)
    }

    pub fn tell(&self, what: ToScript) {
        // After the end of the connection the events end too, which the window sees.
        let _ = self.send.send(what);
    }

    /// Sends `call` at once. The future can wait on any executor.
    fn call<T: DeserializeOwned>(
        &self,
        call: Call,
    ) -> impl Future<Output = Result<T, ExtError>> + Send + use<T> {
        let id = self.next_id();
        self.ask(id, ToScript::Call { id, call })
    }

    /// Writes a changed `config.ts` and loads it. Only for a click of the owner.
    pub fn change_config(
        &self,
        change: ConfigChange,
    ) -> impl Future<Output = Result<ConfigAnswer, ExtError>> + Send + use<> {
        let id = self.next_id();
        self.ask(id, ToScript::ChangeConfig { id, change })
    }

    fn next_id(&self) -> u64 {
        self.waiting.next.fetch_add(1, Ordering::Relaxed)
    }

    /// Sends `what`, whose answer has the same `id`.
    fn ask<T: DeserializeOwned>(
        &self,
        id: u64,
        what: ToScript,
    ) -> impl Future<Output = Result<T, ExtError>> + Send + use<T> {
        let answer = self.waiting.calls.add(id);
        self.tell(what);
        async move {
            let value = answer.await.map_err(|_| gone())??;
            serde_json::from_value(value).map_err(|e| ExtError::Output(e.to_string()))
        }
    }

    pub fn block(
        &self,
        name: &str,
        source: &str,
        note: &str,
    ) -> impl Future<Output = Result<CustomBlockOutput, ExtError>> + Send + use<> {
        self.call(Call::Block {
            name: name.into(),
            source: source.into(),
            note: note.into(),
        })
    }

    pub fn command(
        &self,
        name: &str,
        note: &str,
    ) -> impl Future<Output = Result<(), ExtError>> + Send + use<> {
        self.call(Call::Command {
            name: name.into(),
            note: note.into(),
        })
    }

    /// The text that the slash command types.
    pub fn slash(
        &self,
        name: &str,
        note: &str,
    ) -> impl Future<Output = Result<Option<String>, ExtError>> + Send + use<> {
        self.call(Call::Slash {
            name: name.into(),
            note: note.into(),
        })
    }

    pub fn variable(
        &self,
        name: &str,
        ctx: Value,
    ) -> impl Future<Output = Result<Option<String>, ExtError>> + Send + use<> {
        self.call(Call::Variable {
            name: name.into(),
            ctx,
        })
    }

    pub fn hook(
        &self,
        event: &str,
        payload: Value,
    ) -> impl Future<Output = Result<Value, ExtError>> + Send + use<> {
        self.call(Call::Hook {
            event: event.into(),
            payload,
        })
    }

    pub fn theme(
        &self,
        mode: &str,
        palette: Value,
    ) -> impl Future<Output = Result<Vec<ThemeCall>, ExtError>> + Send + use<> {
        self.call(Call::Theme {
            mode: mode.into(),
            palette,
        })
    }

    pub fn daily(
        &self,
        input: Value,
    ) -> impl Future<Output = Result<Option<DailyNoteSpec>, ExtError>> + Send + use<> {
        self.call(Call::Daily { input })
    }

    pub fn attachments(
        &self,
        note: &str,
    ) -> impl Future<Output = Result<Option<String>, ExtError>> + Send + use<> {
        self.call(Call::Attachments { note: note.into() })
    }

    pub fn render(
        &self,
        kind: SurfaceKind,
        id: &str,
        ctx: Value,
    ) -> impl Future<Output = Result<UiNode, ExtError>> + Send + use<> {
        self.call(Call::Render {
            kind,
            id: id.into(),
            ctx,
        })
    }

    pub fn action(
        &self,
        kind: SurfaceKind,
        id: &str,
        action: &str,
        payload: Value,
    ) -> impl Future<Output = Result<(), ExtError>> + Send + use<> {
        self.call(Call::Action {
            kind,
            id: id.into(),
            action: action.into(),
            payload,
        })
    }

    pub fn key(
        &self,
        id: &str,
        key: &str,
    ) -> impl Future<Output = Result<(), ExtError>> + Send + use<> {
        self.call(Call::Key {
            id: id.into(),
            key: key.into(),
        })
    }

    pub fn pointer(
        &self,
        id: &str,
        event: PointerEvent,
    ) -> impl Future<Output = Result<(), ExtError>> + Send + use<> {
        self.call(Call::Pointer {
            id: id.into(),
            event,
        })
    }

    pub fn tick(
        &self,
        id: &str,
        ms: f64,
    ) -> impl Future<Output = Result<(), ExtError>> + Send + use<> {
        self.call(Call::Tick { id: id.into(), ms })
    }

    pub fn skin(
        &self,
        ask: SkinAsk,
    ) -> impl Future<Output = Result<Vec<Value>, ExtError>> + Send + use<> {
        self.call(Call::Skin(ask))
    }

    pub fn judge(
        &self,
        change: Proposal,
    ) -> impl Future<Output = Result<Verdict, ExtError>> + Send + use<> {
        self.call(Call::Judge(change))
    }

    /// The text of the note with its stamps, or `None` when they change nothing.
    pub fn stamp(
        &self,
        saved: Saved,
    ) -> impl Future<Output = Result<Option<String>, ExtError>> + Send + use<> {
        self.call(Call::Stamp(saved))
    }

    /// What the checks of the config say about the note at `path`.
    pub fn problems(
        &self,
        path: &str,
        text: &str,
    ) -> impl Future<Output = Result<Vec<String>, ExtError>> + Send + use<> {
        self.call(Call::Problems(ProposedFile {
            path: path.into(),
            text: Some(text.into()),
        }))
    }

    /// The shapes of the script for `ask`. `None` when the draw is too old or the script
    /// failed, which an event tells.
    pub fn draw(
        &self,
        run: u64,
        ask: DrawAsk,
    ) -> impl Future<Output = Option<Drawing>> + Send + use<> {
        let id = self.next_id();
        let drawing = self.waiting.draws.add(id);
        let act = CanvasAct::Draw { id, ask };
        self.tell(ToScript::Canvas { run, act });
        async move { drawing.await.ok().flatten() }
    }
}

impl Waiting {
    fn take(&self, told: FromScript, events: &mpsc::UnboundedSender<ScriptEvent>) {
        let event = match told {
            FromScript::Answer { id, result } => {
                return self.calls.answer(id, result);
            }
            FromScript::Drawing { id, drawing } => {
                return self.draws.answer(id, drawing);
            }
            FromScript::State(state) => ScriptEvent::State(state),
            FromScript::Revoked => ScriptEvent::Revoked,
            FromScript::Ui(command) => ScriptEvent::Ui(command),
            FromScript::Canvas { run, event } => ScriptEvent::Canvas { run, event },
        };
        let _ = events.send(event);
    }
}
