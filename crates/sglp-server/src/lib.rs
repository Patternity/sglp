//! Embeddable IPv4-loopback SGLP receiver. The host chooses the active source.
#![forbid(unsafe_code)]

use std::{
    collections::{HashMap, VecDeque},
    io,
    net::{SocketAddr, SocketAddrV4},
    sync::{Arc, Mutex},
    time::Duration,
};

use sglp_core::*;
use sglp_transport::{
    configure, invalid, loopback, random_hex, timed_out, Reader, Writer, HEARTBEAT, IDLE,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::watch,
    task::{JoinHandle, JoinSet},
    time::{sleep_until, timeout_at, Instant},
};

const TICK: Duration = Duration::from_millis(20);

pub type Authorize = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;
pub type AdmitEvent = Arc<dyn Fn(&str, &EventTrigger) -> bool + Send + Sync>;

pub struct Config {
    pub endpoint: SocketAddrV4,
    pub token: Token,
    pub max_connections: usize,
    pub max_sessions: usize,
    pub max_fps: u32,
    pub directional: bool,
    pub events: Option<EventLimits>,
    /// Optional host policy over the self-declared application ID and name.
    /// Callbacks run on the I/O task and must complete promptly.
    pub authorize: Option<Authorize>,
    /// Optional host policy over the authenticated session ID and validated event.
    pub admit_event: Option<AdmitEvent>,
}

struct SessionConfig {
    max_connections: usize,
    max_sessions: usize,
    max_fps: u32,
    directional: bool,
    events: Option<EventLimits>,
    authorize: Option<Authorize>,
    admit_event: Option<AdmitEvent>,
}

impl Config {
    pub fn new(endpoint: SocketAddrV4, token: Token) -> Self {
        Self {
            endpoint,
            token,
            max_connections: 8,
            max_sessions: 4,
            max_fps: 60,
            directional: true,
            events: Some(EventLimits::default()),
            authorize: None,
            admit_event: None,
        }
    }

    fn validate(&self) -> io::Result<()> {
        loopback(self.endpoint)?;
        let valid_events = self.events.as_ref().is_none_or(|limits| {
            (1..=10_000).contains(&limits.max_duration_ms)
                && (1..=10).contains(&limits.max_events_per_second)
                && (1..=32).contains(&limits.max_active_events)
                && limits.max_priority <= 2
        });
        Token::new(self.token.expose_secret().to_owned())
            .map_err(|_| invalid("invalid credential configuration"))?;
        if !(1..=8).contains(&self.max_connections)
            || self.max_sessions == 0
            || self.max_sessions > self.max_connections
            || self.max_sessions > 4
            || !(1..=60).contains(&self.max_fps)
            || !valid_events
        {
            return Err(invalid("invalid server limits"));
        }
        Ok(())
    }
}

/// Generate a 256-bit bearer credential. The host owns storage and provisioning.
pub fn generate_token() -> io::Result<Token> {
    Token::new(random_hex::<32>()?).map_err(invalid)
}

#[derive(Clone, Debug)]
pub struct ReceivedField {
    pub sequence: u32,
    pub received_at: Instant,
    pub eligible_since: Instant,
    pub dimensions: Dimensions,
    pub rgb: Arc<[u8]>,
}

#[derive(Clone, Debug)]
pub struct ActiveEvent {
    pub trigger: EventTrigger,
    pub expires_at: Instant,
}

#[derive(Clone, Debug)]
pub struct SessionSnapshot {
    pub application_id: String,
    pub application_name: String,
    pub welcome: Welcome,
    pub status: SourceStatus,
    pub field: Option<ReceivedField>,
    pub fields_received: u64,
    pub events: Vec<ActiveEvent>,
}

struct Session {
    order: u64,
    view: SessionSnapshot,
    requests: VecDeque<Instant>,
}

struct State {
    token: Option<Token>,
    sessions: HashMap<String, Session>,
    selected: Option<String>,
    order: u64,
}

struct Shared {
    state: Mutex<State>,
    changes: watch::Sender<u64>,
}

impl Shared {
    fn notify(&self) {
        self.changes
            .send_modify(|value| *value = value.wrapping_add(1));
    }

    fn remove(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        state.sessions.remove(id);
        if state.selected.as_deref() == Some(id) {
            state.selected = None;
        }
        drop(state);
        self.notify();
    }
}

pub struct Server {
    endpoint: SocketAddrV4,
    shared: Arc<Shared>,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<io::Result<()>>>,
}

impl Server {
    /// Explicitly enable and start a listener on the current Tokio runtime.
    pub async fn bind(config: Config) -> io::Result<Self> {
        config.validate()?;
        let listener = TcpListener::bind(config.endpoint).await?;
        let SocketAddr::V4(endpoint) = listener.local_addr()? else {
            return Err(invalid("expected IPv4 endpoint"));
        };
        let (changes, _) = watch::channel(0);
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                token: Some(config.token),
                sessions: HashMap::new(),
                selected: None,
                order: 0,
            }),
            changes,
        });
        let (stop, stop_rx) = watch::channel(false);
        let policy = SessionConfig {
            max_connections: config.max_connections,
            max_sessions: config.max_sessions,
            max_fps: config.max_fps,
            directional: config.directional,
            events: config.events,
            authorize: config.authorize,
            admit_event: config.admit_event,
        };
        let task = tokio::spawn(serve(
            listener,
            policy,
            shared.clone(),
            stop.clone(),
            stop_rx,
        ));
        Ok(Self {
            endpoint,
            shared,
            stop,
            task: Some(task),
        })
    }

    pub fn local_addr(&self) -> SocketAddrV4 {
        self.endpoint
    }

    /// Coalesced change notifications. Read a snapshot after a notification.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.shared.changes.subscribe()
    }

    /// A bounded snapshot in authorization order. Field buffers are shared by reference.
    pub fn sessions(&self) -> Vec<SessionSnapshot> {
        let state = self.shared.state.lock().unwrap();
        let now = Instant::now();
        let mut sessions: Vec<_> = state.sessions.values().collect();
        sessions.sort_unstable_by_key(|session| session.order);
        sessions
            .into_iter()
            .map(|session| {
                let mut view = session.view.clone();
                view.status = source_status(&view, state.selected.as_deref(), now);
                view.events.retain(|event| event.expires_at > now);
                view
            })
            .collect()
    }

    /// Select a directional session or clear native ownership to let the host fall back.
    pub fn select_source(&self, id: Option<&str>) -> io::Result<()> {
        let mut state = self.shared.state.lock().unwrap();
        if let Some(id) = id {
            if state
                .sessions
                .get(id)
                .is_none_or(|session| session.view.welcome.field.is_none())
            {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "directional session unavailable",
                ));
            }
        }
        if state.selected.as_deref() != id {
            state.selected = id.map(str::to_owned);
            drop(state);
            self.shared.notify();
        }
        Ok(())
    }

    pub fn revoke_session(&self, id: &str) {
        self.shared.remove(id);
    }

    /// Rotation revokes every existing session. None disables authentication.
    pub fn replace_credential(&self, token: Option<Token>) -> io::Result<()> {
        if let Some(token) = &token {
            Token::new(token.expose_secret().to_owned())
                .map_err(|_| invalid("invalid credential configuration"))?;
        }
        let mut state = self.shared.state.lock().unwrap();
        state.token = token;
        state.sessions.clear();
        state.selected = None;
        drop(state);
        self.shared.notify();
        Ok(())
    }

    pub async fn shutdown(mut self) -> io::Result<()> {
        self.stop.send_replace(true);
        self.task
            .take()
            .expect("server task exists")
            .await
            .map_err(io::Error::other)?
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.send_replace(true);
    }
}

fn source_status(view: &SessionSnapshot, selected: Option<&str>, now: Instant) -> SourceStatus {
    let (state, reason) = match (&view.welcome.field, &view.field) {
        (None, _) => (SourceState::Disabled, "events_only"),
        (Some(grant), Some(field))
            if now.duration_since(field.received_at)
                > Duration::from_millis(u64::from(grant.stale_after_ms)) =>
        {
            (SourceState::Stale, "field_timeout")
        }
        (_, None) => (SourceState::Standby, "awaiting_frame"),
        _ if selected == Some(view.welcome.session_id.as_str()) => {
            (SourceState::Active, "selected")
        }
        _ if selected.is_some() => (SourceState::Standby, "other_source_active"),
        _ => (SourceState::Disabled, "user_mode"),
    };
    SourceStatus {
        state,
        reason: reason.into(),
    }
}

impl SessionSnapshot {
    /// Freshness is independent of host selection.
    pub fn fresh_field(&self) -> Option<&ReceivedField> {
        let grant = self.welcome.field.as_ref()?;
        self.field.as_ref().filter(|field| {
            field.received_at.elapsed() <= Duration::from_millis(u64::from(grant.stale_after_ms))
        })
    }
}

async fn serve(
    listener: TcpListener,
    config: SessionConfig,
    shared: Arc<Shared>,
    shutdown: watch::Sender<bool>,
    mut stop: watch::Receiver<bool>,
) -> io::Result<()> {
    let config = Arc::new(config);
    let mut tasks = JoinSet::new();
    let result = loop {
        tokio::select! {
            _ = stop.changed() => break Ok(()),
            _ = tasks.join_next(), if !tasks.is_empty() => {}
            accepted = listener.accept() => {
                let (socket, peer) = match accepted {
                    Ok(value) => value,
                    Err(error) => break Err(error),
                };
                if tasks.len() >= config.max_connections || !matches!(peer, SocketAddr::V4(address) if address.ip().is_loopback()) {
                    continue;
                }
                let deadline = Instant::now() + IDLE;
                let shared = shared.clone();
                let config = config.clone();
                let stop = stop.clone();
                tasks.spawn(async move {
                    let _ = session(socket, config, shared, stop, deadline).await;
                });
            }
        }
    };
    drop(listener);
    shutdown.send_replace(true);
    while tasks.join_next().await.is_some() {}
    result
}

enum Refusal {
    Authentication,
    Policy,
    Capacity,
    Internal,
}

fn token_matches(expected: &Token, supplied: &Token) -> bool {
    use subtle::ConstantTimeEq;
    bool::from(
        expected
            .expose_secret()
            .as_bytes()
            .ct_eq(supplied.expose_secret().as_bytes()),
    )
}

fn register(
    config: &SessionConfig,
    shared: &Shared,
    hello: Hello,
) -> Result<(Welcome, SourceStatus), Refusal> {
    let authenticates = |state: &State| {
        state
            .token
            .as_ref()
            .is_some_and(|token| token_matches(token, &hello.token))
    };
    if !authenticates(&shared.state.lock().unwrap()) {
        return Err(Refusal::Authentication);
    }
    if config
        .authorize
        .as_ref()
        .is_some_and(|allow| !allow(&hello.application_id, &hello.application_name))
    {
        return Err(Refusal::Policy);
    }
    let mut capabilities = Vec::new();
    let field = hello.field.filter(|_| config.directional).map(|field| {
        capabilities.push(Capability::DirectionalLighting);
        let max_fps = field.target_fps.min(config.max_fps);
        FieldGrant {
            width: field.width,
            height: field.height,
            format: field.format,
            max_fps,
            stale_after_ms: 500_u32.max(3000_u32.div_ceil(max_fps)),
        }
    });
    let event_limits = config
        .events
        .clone()
        .filter(|_| hello.capabilities.contains(&Capability::Events));
    if event_limits.is_some() {
        capabilities.push(Capability::Events);
    }
    if capabilities.is_empty() {
        return Err(Refusal::Policy);
    }
    let session_id = random_hex::<16>().map_err(|_| Refusal::Internal)?;
    let mut state = shared.state.lock().unwrap();
    // Policy callbacks and random generation must not allow a rotated credential to race registration.
    if !state
        .token
        .as_ref()
        .is_some_and(|token| token_matches(token, &hello.token))
    {
        return Err(Refusal::Authentication);
    }
    if state.sessions.len() >= config.max_sessions {
        return Err(Refusal::Capacity);
    }
    if state.sessions.contains_key(&session_id) {
        return Err(Refusal::Internal);
    }
    let welcome = Welcome {
        protocol_version: VERSION,
        session_id: session_id.clone(),
        capabilities,
        field,
        heartbeat_interval_ms: HEARTBEAT_INTERVAL_MS,
        idle_timeout_ms: IDLE_TIMEOUT_MS,
        max_payload_bytes: MAX_PAYLOAD_BYTES,
        event_limits,
    };
    let mut view = SessionSnapshot {
        application_id: hello.application_id,
        application_name: hello.application_name,
        welcome: welcome.clone(),
        status: SourceStatus {
            state: SourceState::Standby,
            reason: String::new(),
        },
        field: None,
        fields_received: 0,
        events: Vec::new(),
    };
    view.status = source_status(&view, state.selected.as_deref(), Instant::now());
    let initial = view.status.clone();
    let order = state.order;
    state.order += 1;
    state.sessions.insert(
        session_id,
        Session {
            order,
            view,
            requests: VecDeque::new(),
        },
    );
    drop(state);
    shared.notify();
    Ok((welcome, initial))
}

struct Registration<'a> {
    shared: &'a Shared,
    id: &'a str,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.shared.remove(self.id);
    }
}

fn protocol_error(code: &str, fatal: bool) -> ControlMessage {
    ControlMessage::Error(ErrorMessage {
        code: code.into(),
        message: None,
        fatal,
    })
}

async fn session(
    socket: TcpStream,
    config: Arc<SessionConfig>,
    shared: Arc<Shared>,
    mut stop: watch::Receiver<bool>,
    deadline: Instant,
) -> io::Result<()> {
    configure(&socket)?;
    let (mut rx, mut tx) = socket.into_split();
    let (mut reader, mut writer) = (Reader::default(), Writer::default());
    let first = tokio::select! {
        _ = stop.changed() => return Ok(()),
        result = timeout_at(deadline, reader.next(&mut rx)) => result,
    };
    let (header, bytes) = match first {
        Ok(result) => result?,
        Err(_) => {
            let _ = writer
                .control(&mut tx, protocol_error("handshake_timeout", true))
                .await;
            return Err(timed_out());
        }
    };
    if header.message_type != MessageType::Hello {
        if header.message_type != MessageType::Error {
            writer
                .control(&mut tx, protocol_error("invalid_header", true))
                .await?;
        }
        return Ok(());
    }
    let registration = match ControlMessage::decode(MessageType::Hello, bytes) {
        Ok(ControlMessage::Hello(hello)) => register(&config, &shared, hello),
        _ => Err(Refusal::Authentication),
    };
    let (welcome, initial) = match registration {
        Ok(value) => value,
        Err(error) => {
            let code = match error {
                Refusal::Authentication => "authentication_failed",
                Refusal::Policy => "policy_denied",
                Refusal::Capacity => "server_busy",
                Refusal::Internal => "internal_error",
            };
            writer.control(&mut tx, protocol_error(code, true)).await?;
            return Ok(());
        }
    };
    let id = welcome.session_id.clone();
    let _registration = Registration {
        shared: &shared,
        id: &id,
    };
    let dimensions = welcome
        .field
        .as_ref()
        .map(FieldGrant::dimensions)
        .transpose()
        .map_err(invalid)?;
    reader.set_field(dimensions);
    timeout_at(deadline, async {
        writer
            .control(&mut tx, ControlMessage::Welcome(welcome))
            .await?;
        writer
            .control(&mut tx, ControlMessage::SourceStatus(initial.clone()))
            .await
    })
    .await
    .map_err(|_| timed_out())??;
    let mut last_status = initial;
    let mut changes = shared.changes.subscribe();
    let mut last_input = Instant::now();
    loop {
        let now = Instant::now();
        let (status, expired) = {
            let mut state = shared.state.lock().unwrap();
            let selected = state.selected.clone();
            let Some(session) = state.sessions.get_mut(&id) else {
                return Ok(());
            };
            let old_count = session.view.events.len();
            session.view.events.retain(|event| event.expires_at > now);
            let expired = old_count != session.view.events.len();
            (
                source_status(&session.view, selected.as_deref(), now),
                expired,
            )
        };
        if expired || status != last_status {
            shared.notify();
        }
        if *stop.borrow() {
            return writer.control(&mut tx, ControlMessage::Goodbye).await;
        }
        if now.duration_since(last_input) >= IDLE {
            return Err(timed_out());
        }
        if status != last_status {
            writer
                .control(&mut tx, ControlMessage::SourceStatus(status.clone()))
                .await?;
            last_status = status;
        }
        if writer.last_write.elapsed() >= HEARTBEAT {
            writer.control(&mut tx, ControlMessage::Heartbeat).await?;
        }
        tokio::select! {
            _ = stop.changed() => {}
            _ = changes.changed() => {}
            _ = sleep_until((now + TICK).min(last_input + IDLE)) => {}
            incoming = reader.next(&mut rx) => {
                let (header, payload) = incoming?;
                if !shared.state.lock().unwrap().sessions.contains_key(&id) {
                    return Ok(());
                }
                let outcome = process(&shared, &config, &id, dimensions, header, payload);
                if outcome.valid {
                    last_input = Instant::now();
                }
                if let Some(reply) = outcome.reply {
                    writer.control(&mut tx, reply).await?;
                }
                if outcome.close {
                    return Ok(());
                }
            }
        }
    }
}

#[derive(Default)]
struct Outcome {
    valid: bool,
    close: bool,
    reply: Option<ControlMessage>,
}

fn event_reply(
    id: String,
    operation: EventOperation,
    status: EventStatus,
    reason: Option<&str>,
    valid: bool,
) -> Outcome {
    Outcome {
        valid,
        close: false,
        reply: Some(ControlMessage::EventResult(EventResult {
            id,
            operation,
            status,
            reason: reason.map(str::to_owned),
        })),
    }
}

fn process(
    shared: &Shared,
    config: &SessionConfig,
    id: &str,
    dimensions: Option<Dimensions>,
    header: Header,
    bytes: &[u8],
) -> Outcome {
    let now = Instant::now();
    if let Some(dimensions) = dimensions.filter(|_| header.message_type == MessageType::LightField)
    {
        let mut state = shared.state.lock().unwrap();
        let Some(session) = state.sessions.get_mut(id) else {
            return Outcome {
                close: true,
                ..Outcome::default()
            };
        };
        let eligible_since = session
            .view
            .fresh_field()
            .map_or(now, |field| field.eligible_since);
        session.view.field = Some(ReceivedField {
            sequence: header.sequence,
            received_at: now,
            eligible_since,
            dimensions,
            rgb: Arc::from(bytes),
        });
        session.view.fields_received += 1;
        drop(state);
        shared.notify();
        return Outcome {
            valid: true,
            ..Outcome::default()
        };
    }
    let decoded = ControlMessage::decode(header.message_type, bytes);
    match header.message_type {
        MessageType::Heartbeat => Outcome {
            valid: true,
            ..Outcome::default()
        },
        MessageType::Goodbye => Outcome {
            valid: true,
            close: true,
            reply: None,
        },
        MessageType::Error => match decoded {
            Ok(ControlMessage::Error(error)) => Outcome {
                valid: true,
                close: error.fatal,
                reply: None,
            },
            _ => Outcome {
                close: true,
                ..Outcome::default()
            },
        },
        MessageType::EventTrigger | MessageType::EventCancel => {
            process_event(shared, config, id, header.message_type, bytes, decoded, now)
        }
        _ => Outcome {
            close: true,
            reply: Some(protocol_error("invalid_header", true)),
            valid: false,
        },
    }
}

fn process_event(
    shared: &Shared,
    config: &SessionConfig,
    id: &str,
    kind: MessageType,
    bytes: &[u8],
    decoded: Result<ControlMessage, Error>,
    now: Instant,
) -> Outcome {
    let operation = if kind == MessageType::EventTrigger {
        EventOperation::Trigger
    } else {
        EventOperation::Cancel
    };
    let event_id = match &decoded {
        Ok(ControlMessage::EventTrigger(event)) => event.id.clone(),
        Ok(ControlMessage::EventCancel(event)) => event.id.clone(),
        _ => match event_request_id(bytes) {
            Ok(id) => id,
            Err(_) => {
                return Outcome {
                    reply: Some(protocol_error("invalid_payload", false)),
                    ..Outcome::default()
                }
            }
        },
    };
    let mut state = shared.state.lock().unwrap();
    let Some(session) = state.sessions.get_mut(id) else {
        return Outcome {
            close: true,
            ..Outcome::default()
        };
    };
    let Some(limits) = &session.view.welcome.event_limits else {
        return event_reply(
            event_id,
            operation,
            EventStatus::Rejected,
            Some("policy"),
            false,
        );
    };
    let valid = match &decoded {
        Ok(ControlMessage::EventTrigger(event)) => event.validate_for(limits).is_ok(),
        Ok(ControlMessage::EventCancel(_)) => true,
        _ => false,
    };
    session
        .requests
        .retain(|time| now.duration_since(*time) < Duration::from_secs(1));
    if session.requests.len() >= limits.max_events_per_second as usize {
        return event_reply(
            event_id,
            operation,
            EventStatus::Rejected,
            Some("rate_limited"),
            valid,
        );
    }
    session.requests.push_back(now);
    if !valid {
        return event_reply(
            event_id,
            operation,
            EventStatus::Rejected,
            Some("invalid_payload"),
            false,
        );
    }
    let max_active = limits.max_active_events as usize;
    drop(state);
    let allowed = match &decoded {
        Ok(ControlMessage::EventTrigger(event)) => config
            .admit_event
            .as_ref()
            .is_none_or(|allow| allow(id, event)),
        _ => true,
    };
    let mut state = shared.state.lock().unwrap();
    let Some(session) = state.sessions.get_mut(id) else {
        return Outcome {
            close: true,
            ..Outcome::default()
        };
    };
    let events = &mut session.view.events;
    events.retain(|event| event.expires_at > now);
    let (status, reason) = match decoded {
        Ok(ControlMessage::EventTrigger(event)) => {
            if events
                .iter()
                .any(|existing| existing.trigger.id == event_id)
            {
                (EventStatus::Rejected, Some("duplicate_id"))
            } else if events.len() >= max_active {
                (EventStatus::Rejected, Some("capacity"))
            } else if !allowed {
                (EventStatus::Rejected, Some("policy"))
            } else {
                let expires_at =
                    Instant::now() + Duration::from_millis(u64::from(event.duration_ms));
                events.push(ActiveEvent {
                    trigger: event,
                    expires_at,
                });
                (EventStatus::Accepted, None)
            }
        }
        Ok(ControlMessage::EventCancel(_)) => {
            let count = events.len();
            events.retain(|event| event.trigger.id != event_id);
            (
                if events.len() == count {
                    EventStatus::NotFound
                } else {
                    EventStatus::Cancelled
                },
                None,
            )
        }
        _ => unreachable!("event validated above"),
    };
    drop(state);
    shared.notify();
    event_reply(event_id, operation, status, reason, true)
}
