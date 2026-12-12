//! Asynchronous SGLP producer with a bounded, nonblocking publication API.
#![forbid(unsafe_code)]

use std::{
    collections::VecDeque,
    io,
    net::SocketAddrV4,
    sync::{Arc, Mutex, TryLockError},
    time::Duration,
};

use sglp_core::{
    ControlMessage, ErrorMessage, EventCancel, EventResult, EventTrigger, Hello, MessageType,
    SourceStatus, Welcome,
};
use sglp_transport::{
    configure, invalid, loopback, random_hex, timed_out, Reader, Writer, HEARTBEAT, IDLE,
};
use tokio::{
    net::TcpStream,
    sync::{broadcast, watch, Notify},
    task::JoinHandle,
    time::{sleep, sleep_until, timeout, Instant},
};

const MAX_CONTROLS: usize = 32;
const MAX_NOTICES: usize = 32;

#[derive(Clone, Debug)]
pub struct Options {
    pub endpoint: SocketAddrV4,
    pub hello: Hello,
    pub reconnect: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConnectionState {
    Connecting,
    Connected {
        welcome: Arc<Welcome>,
        source: SourceStatus,
    },
    WaitingToRetry,
    Disconnected,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    EventResult(EventResult),
    ProtocolError(ErrorMessage),
    TransportError(io::ErrorKind),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubmitError {
    Disconnected,
    UnsupportedCapability,
    InvalidPayload,
    QueueFull,
    Busy,
}

impl std::fmt::Display for SubmitError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for SubmitError {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueueStats {
    pub pending_fields: usize,
    pub pending_controls: usize,
    pub replaced_fields: u64,
    pub sent_fields: u64,
    pub discarded_fields: u64,
}

#[derive(Default)]
struct Inbox {
    welcome: Option<Arc<Welcome>>,
    field: Option<Vec<u8>>,
    controls: VecDeque<ControlMessage>,
    stats: QueueStats,
}

#[derive(Default)]
struct Shared {
    inbox: Mutex<Inbox>,
    ready: Notify,
}

pub struct Client {
    shared: Arc<Shared>,
    state: watch::Receiver<ConnectionState>,
    notices: broadcast::Sender<Notice>,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

impl Client {
    /// Start a background connection on the current Tokio runtime.
    pub fn connect(options: Options) -> io::Result<Self> {
        loopback(options.endpoint)?;
        options
            .hello
            .validate()
            .map_err(|_| invalid("invalid HELLO configuration"))?;
        let runtime = tokio::runtime::Handle::try_current().map_err(io::Error::other)?;
        let shared = Arc::new(Shared::default());
        let (state_tx, state) = watch::channel(ConnectionState::Connecting);
        let (notices, _) = broadcast::channel(MAX_NOTICES);
        let (stop, stop_rx) = watch::channel(false);
        let task = runtime.spawn(run(
            options,
            shared.clone(),
            state_tx,
            notices.clone(),
            stop_rx,
        ));
        Ok(Self {
            shared,
            state,
            notices,
            stop,
            task: Some(task),
        })
    }

    pub fn state(&self) -> watch::Receiver<ConnectionState> {
        self.state.clone()
    }

    /// The receiver reports lag if more than 32 notices are left unread.
    pub fn notices(&self) -> broadcast::Receiver<Notice> {
        self.notices.subscribe()
    }

    pub fn queue_stats(&self) -> Result<QueueStats, SubmitError> {
        let inbox = self.inbox()?;
        Ok(QueueStats {
            pending_fields: usize::from(inbox.field.is_some()),
            pending_controls: inbox.controls.len(),
            ..inbox.stats
        })
    }

    /// Transfer one complete frame to the worker. Success reports local enqueue only.
    /// Returns true if an older pending frame was replaced.
    pub fn publish_field(&self, rgb: Vec<u8>) -> Result<bool, SubmitError> {
        let mut inbox = self.inbox()?;
        let welcome = inbox.welcome.as_ref().ok_or(SubmitError::Disconnected)?;
        let grant = welcome
            .field
            .as_ref()
            .ok_or(SubmitError::UnsupportedCapability)?;
        let field = grant
            .decode_field(&rgb)
            .map_err(|_| SubmitError::InvalidPayload)?;
        if !field.has_uniform_poles() {
            return Err(SubmitError::InvalidPayload);
        }
        let replaced = inbox.field.replace(rgb).is_some();
        inbox.stats.replaced_fields += u64::from(replaced);
        drop(inbox);
        self.shared.ready.notify_one();
        Ok(replaced)
    }

    pub fn trigger_event(&self, event: EventTrigger) -> Result<(), SubmitError> {
        self.submit(ControlMessage::EventTrigger(event))
    }

    pub fn cancel_event(&self, id: String) -> Result<(), SubmitError> {
        self.submit(ControlMessage::EventCancel(EventCancel { id }))
    }

    fn inbox(&self) -> Result<std::sync::MutexGuard<'_, Inbox>, SubmitError> {
        self.shared.inbox.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => SubmitError::Busy,
            TryLockError::Poisoned(_) => SubmitError::Disconnected,
        })
    }

    fn submit(&self, control: ControlMessage) -> Result<(), SubmitError> {
        let mut inbox = self.inbox()?;
        let welcome = inbox.welcome.as_ref().ok_or(SubmitError::Disconnected)?;
        let limits = welcome
            .event_limits
            .as_ref()
            .ok_or(SubmitError::UnsupportedCapability)?;
        match &control {
            ControlMessage::EventTrigger(event) => event.validate_for(limits),
            _ => control.validate(),
        }
        .map_err(|_| SubmitError::InvalidPayload)?;
        if inbox.controls.len() == MAX_CONTROLS {
            return Err(SubmitError::QueueFull);
        }
        inbox.controls.push_back(control);
        drop(inbox);
        self.shared.ready.notify_one();
        Ok(())
    }

    pub async fn disconnect(mut self) {
        self.stop.send_replace(true);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop.send_replace(true);
    }
}

async fn run(
    options: Options,
    shared: Arc<Shared>,
    state: watch::Sender<ConnectionState>,
    notices: broadcast::Sender<Notice>,
    mut stop: watch::Receiver<bool>,
) {
    let mut backoff = Duration::from_millis(250);
    while !*stop.borrow() {
        state.send_replace(ConnectionState::Connecting);
        let connection = tokio::select! {
            _ = stop.changed() => break,
            result = timeout(IDLE, handshake(&options, &notices)) => result.unwrap_or_else(|_| Err(timed_out())),
        };
        let result = match connection {
            Ok((socket, reader, writer, welcome, source)) => {
                backoff = Duration::from_millis(250);
                let welcome = Arc::new(welcome);
                shared.inbox.lock().unwrap().welcome = Some(welcome.clone());
                state.send_replace(ConnectionState::Connected {
                    welcome: welcome.clone(),
                    source,
                });
                let result = connected(
                    socket, reader, writer, &shared, &state, &notices, welcome, &mut stop,
                )
                .await;
                let mut inbox = shared.inbox.lock().unwrap();
                inbox.welcome = None;
                inbox.stats.discarded_fields += u64::from(inbox.field.take().is_some());
                inbox.controls.clear();
                result
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            let _ = notices.send(Notice::TransportError(error.kind()));
        }
        if !options.reconnect || *stop.borrow() {
            break;
        }
        state.send_replace(ConnectionState::WaitingToRetry);
        let random = random_hex::<1>()
            .ok()
            .and_then(|hex| u8::from_str_radix(&hex, 16).ok())
            .unwrap_or_default();
        let jitter = backoff.mul_f64(f64::from(random) / 1020.0);
        let maximum = Duration::from_secs(5);
        tokio::select! {
            _ = stop.changed() => break,
            _ = sleep((backoff + jitter).min(maximum)) => {}
        }
        backoff = (backoff * 2).min(maximum);
    }
    state.send_replace(ConnectionState::Disconnected);
}

async fn handshake(
    options: &Options,
    notices: &broadcast::Sender<Notice>,
) -> io::Result<(TcpStream, Reader, Writer, Welcome, SourceStatus)> {
    let mut socket = TcpStream::connect(options.endpoint).await?;
    configure(&socket)?;
    let (mut reader, mut writer) = (Reader::default(), Writer::default());
    writer
        .control(&mut socket, ControlMessage::Hello(options.hello.clone()))
        .await?;
    let (header, bytes) = reader.next(&mut socket).await?;
    let welcome = match ControlMessage::decode(header.message_type, bytes).map_err(invalid)? {
        ControlMessage::Welcome(welcome) => welcome,
        ControlMessage::Error(error) => {
            let _ = notices.send(Notice::ProtocolError(error));
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        _ => return Err(invalid("expected WELCOME")),
    };
    welcome.validate_for(&options.hello).map_err(invalid)?;
    let (header, bytes) = reader.next(&mut socket).await?;
    let ControlMessage::SourceStatus(source) =
        ControlMessage::decode(header.message_type, bytes).map_err(invalid)?
    else {
        return Err(invalid("expected initial SOURCE_STATUS"));
    };
    Ok((socket, reader, writer, welcome, source))
}

enum Send {
    Control(ControlMessage),
    Field(Vec<u8>),
    Nothing,
}

async fn next_send(shared: &Shared, next_field: Instant) -> Send {
    loop {
        let notified = shared.ready.notified();
        let pending_field = {
            let mut inbox = shared.inbox.lock().unwrap();
            if let Some(control) = inbox.controls.pop_front() {
                return Send::Control(control);
            }
            if Instant::now() >= next_field {
                if let Some(field) = inbox.field.take() {
                    return Send::Field(field);
                }
            }
            inbox.field.is_some()
        };
        if pending_field {
            tokio::select! {
                _ = notified => {}
                _ = sleep_until(next_field) => {}
            }
        } else {
            notified.await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn connected(
    socket: TcpStream,
    mut reader: Reader,
    mut writer: Writer,
    shared: &Shared,
    state: &watch::Sender<ConnectionState>,
    notices: &broadcast::Sender<Notice>,
    welcome: Arc<Welcome>,
    stop: &mut watch::Receiver<bool>,
) -> io::Result<()> {
    let (mut rx, mut tx) = socket.into_split();
    let mut last_input = Instant::now();
    let mut next_field = last_input;
    let mut sends = VecDeque::new();
    let period = welcome
        .field
        .as_ref()
        .map(|field| Duration::from_nanos(1_000_000_000_u64.div_ceil(u64::from(field.max_fps))));
    loop {
        if *stop.borrow() {
            return writer.control(&mut tx, ControlMessage::Goodbye).await;
        }
        if last_input.elapsed() >= IDLE {
            return Err(timed_out());
        }
        let outgoing = tokio::select! {
            result = reader.next(&mut rx) => {
                let (header, payload) = result?;
                match ControlMessage::decode(header.message_type, payload).map_err(invalid)? {
                    ControlMessage::SourceStatus(source) => {
                        state.send_replace(ConnectionState::Connected { welcome: welcome.clone(), source });
                    }
                    ControlMessage::EventResult(result) if welcome.event_limits.is_some() => {
                        let _ = notices.send(Notice::EventResult(result));
                    }
                    ControlMessage::Error(error) => {
                        let fatal = error.fatal;
                        let _ = notices.send(Notice::ProtocolError(error));
                        if fatal { return Err(invalid("server closed the session")); }
                    }
                    ControlMessage::Goodbye => return Ok(()),
                    ControlMessage::Heartbeat => {}
                    _ => return Err(invalid("unexpected server message")),
                }
                last_input = Instant::now();
                Send::Nothing
            }
            _ = stop.changed() => Send::Nothing,
            _ = sleep_until(last_input + IDLE) => Send::Nothing,
            _ = sleep_until(writer.last_write + HEARTBEAT) => Send::Control(ControlMessage::Heartbeat),
            message = next_send(shared, next_field) => message,
        };
        match outgoing {
            Send::Control(message) => writer.control(&mut tx, message).await?,
            Send::Field(field) => {
                let started = Instant::now();
                let result = writer.frame(&mut tx, MessageType::LightField, &field).await;
                {
                    let mut inbox = shared.inbox.lock().unwrap();
                    inbox.stats.sent_fields += u64::from(result.is_ok());
                    inbox.stats.discarded_fields += u64::from(result.is_err());
                }
                result?;
                let period = period.expect("only directional sessions enqueue fields");
                let scheduled = next_field + period;
                next_field = if scheduled > started {
                    scheduled
                } else {
                    started + period
                };
                let one_second = Duration::from_secs(1);
                sends.retain(|sent| started.duration_since(*sent) < one_second);
                sends.push_back(started);
                let limit = welcome
                    .field
                    .as_ref()
                    .expect("directional grant exists")
                    .max_fps as usize;
                if sends.len() == limit {
                    next_field = next_field.max(sends[0] + one_second);
                }
            }
            Send::Nothing => {}
        }
    }
}
