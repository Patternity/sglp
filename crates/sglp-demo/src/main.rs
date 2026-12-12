#![forbid(unsafe_code)]

use std::{
    collections::HashMap,
    env,
    error::Error,
    io,
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use sglp_client::{Client, ConnectionState, Notice, Options, QueueStats, SubmitError};
use sglp_core::{
    Capability, Dimensions, EventTrigger, FieldFormat, FieldRequest, Hello, Token,
    DEFAULT_ENDPOINT, VERSION,
};
use sglp_server::{Config, Server, SessionSnapshot};
use tokio::time::{interval, sleep, timeout, Instant, MissedTickBehavior};

const USAGE: &str = "sglp-demo <sender|receiver|benchmark>
  --endpoint 127.0.0.1:47680   IPv4 loopback endpoint
  --width 16|32|64|128         Height is half the width
  --fps 1..60                  Target frame rate
  --pattern uniform|canonical|rotate|multiple|vertical|waves|seam|pole
  --color RRGGBB               Uniform color
  --intensity 0..1             Field and event intensity
  --duration SECONDS           Run duration (default 5 for sender, 15 for benchmark)
  --event omni|directional     Send one event at startup
  --event-ms 1..10000          Event lifetime
  --cancel-after-ms MS         Cancel the event after this delay

Sender and receiver read their shared credential from SGLP_TOKEN. Benchmark
runs an embedded pair on an ephemeral loopback port with an in-memory token.";

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Clone, Copy)]
enum Pattern {
    Uniform,
    Canonical,
    Rotate,
    Multiple,
    Vertical,
    Waves,
    Seam,
    Pole,
}

impl std::str::FromStr for Pattern {
    type Err = io::Error;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        Ok(match value {
            "uniform" => Self::Uniform,
            "canonical" => Self::Canonical,
            "rotate" => Self::Rotate,
            "multiple" => Self::Multiple,
            "vertical" => Self::Vertical,
            "waves" => Self::Waves,
            "seam" => Self::Seam,
            "pole" => Self::Pole,
            _ => return Err(input("unknown pattern")),
        })
    }
}

struct Settings {
    endpoint: SocketAddrV4,
    dimensions: Dimensions,
    fps: u32,
    duration: Option<Duration>,
    pattern: Pattern,
    intensity: f64,
    color: [u8; 3],
    event: Option<bool>,
    event_ms: u32,
    cancel: Option<Duration>,
}

fn input(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

impl Settings {
    fn parse(args: impl Iterator<Item = String>) -> Result<Self> {
        let mut args = args;
        let mut values = HashMap::new();
        while let Some(flag) = args.next() {
            if !matches!(
                flag.as_str(),
                "--endpoint"
                    | "--width"
                    | "--fps"
                    | "--duration"
                    | "--pattern"
                    | "--intensity"
                    | "--color"
                    | "--event"
                    | "--event-ms"
                    | "--cancel-after-ms"
            ) {
                return Err(input("unknown option; use --help").into());
            }
            let value = args.next().ok_or_else(|| input("missing option value"))?;
            if values.insert(flag, value).is_some() {
                return Err(input("duplicate option").into());
            }
        }
        let get = |flag: &str| values.get(flag).map(String::as_str);
        let width: u16 = get("--width").unwrap_or("128").parse()?;
        let fps = get("--fps").unwrap_or("60").parse()?;
        let intensity = get("--intensity").unwrap_or("1").parse()?;
        let duration = get("--duration")
            .map(str::parse::<u64>)
            .transpose()?
            .map(Duration::from_secs);
        let event_ms = get("--event-ms").unwrap_or("1000").parse()?;
        let color = get("--color").unwrap_or("ff0000").trim_start_matches('#');
        if !(1..=60).contains(&fps)
            || !(0.0..=1.0).contains(&intensity)
            || !(1..=10_000).contains(&event_ms)
            || color.len() != 6
            || !color.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(input("FPS, duration, intensity or RGB value is out of range").into());
        }
        let color = [
            u8::from_str_radix(&color[..2], 16)?,
            u8::from_str_radix(&color[2..4], 16)?,
            u8::from_str_radix(&color[4..], 16)?,
        ];
        let event = match get("--event") {
            None => None,
            Some("omni") => Some(false),
            Some("directional") => Some(true),
            _ => return Err(input("event must be omni or directional").into()),
        };
        Ok(Self {
            endpoint: get("--endpoint").unwrap_or(DEFAULT_ENDPOINT).parse()?,
            dimensions: Dimensions::new(width, width / 2)?,
            fps,
            duration,
            pattern: get("--pattern").unwrap_or("canonical").parse()?,
            intensity,
            color,
            event,
            event_ms,
            cancel: get("--cancel-after-ms")
                .map(str::parse::<u64>)
                .transpose()?
                .map(Duration::from_millis),
        })
    }

    fn hello(&self, token: Token) -> Hello {
        let mut capabilities = vec![Capability::DirectionalLighting];
        if self.event.is_some() {
            capabilities.push(Capability::Events);
        }
        Hello {
            protocol_version: VERSION,
            application_id: "org.patternity.sglp-demo".into(),
            application_name: "SGLP Demo".into(),
            token,
            capabilities,
            field: Some(FieldRequest {
                width: self.dimensions.width() as u16,
                height: self.dimensions.height() as u16,
                format: FieldFormat::Rgb8Srgb,
                target_fps: self.fps,
            }),
        }
    }
}

fn frames(period: Duration) -> tokio::time::Interval {
    let mut ticks = interval(period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    ticks
}

fn sphere(azimuth: f64, elevation: f64) -> [f64; 3] {
    [
        azimuth.sin() * elevation.cos(),
        azimuth.cos() * elevation.cos(),
        elevation.sin(),
    ]
}

fn frame(settings: &Settings, dimensions: Dimensions, time: f64) -> Vec<u8> {
    let moving = sphere(time, 0.0);
    let sources: &[([f64; 3], [f64; 3])] = match settings.pattern {
        Pattern::Canonical => &[
            (sglp_core::FORWARD, [1.0, 0.0, 0.0]),
            (sglp_core::RIGHT, [0.0, 0.0, 1.0]),
            (sglp_core::BEHIND, [0.0, 1.0, 0.0]),
            (sglp_core::LEFT, [1.0, 1.0, 0.0]),
        ],
        Pattern::Rotate => &[(moving, [1.0, 0.2, 0.0])],
        Pattern::Multiple => &[
            (moving, [1.0, 0.0, 0.0]),
            (sphere(-time * 0.8, time.sin() * 0.7), [0.0, 1.0, 0.0]),
            (sphere(time * 1.3 + 2.0, -0.5), [0.0, 0.0, 1.0]),
        ],
        Pattern::Vertical => &[(sphere(0.0, time.sin() * 1.2), [1.0, 0.6, 0.0])],
        Pattern::Seam => &[(
            sphere(std::f64::consts::PI + time.sin(), 0.0),
            [1.0, 0.0, 0.4],
        )],
        Pattern::Pole => &[(
            sphere(0.0, time + std::f64::consts::FRAC_PI_2),
            [0.0, 0.7, 1.0],
        )],
        Pattern::Uniform | Pattern::Waves => &[],
    };
    let mut bytes = Vec::with_capacity(dimensions.payload_len());
    for row in 0..dimensions.height() {
        for column in 0..dimensions.width() {
            let direction = dimensions
                .direction(column, row)
                .expect("coordinates are in range");
            let mut color = match settings.pattern {
                Pattern::Uniform => settings.color.map(|channel| f64::from(channel) / 255.0),
                Pattern::Waves => {
                    let phase = direction[2] * 10.0 + direction[1] * 4.0 - time * 4.0;
                    [0.0, 2.1, 4.2].map(|offset| ((phase + offset).sin() + 1.0) * 0.5)
                }
                _ => [0.0; 3],
            };
            for (source, rgb) in sources {
                let weight = direction
                    .into_iter()
                    .zip(source)
                    .map(|(a, b)| a * b)
                    .sum::<f64>()
                    .max(0.0)
                    .powi(8);
                for (value, channel) in color.iter_mut().zip(rgb) {
                    *value += channel * weight;
                }
            }
            bytes.extend(color.map(|channel| {
                (channel.clamp(0.0, 1.0) * settings.intensity * 255.0).round() as u8
            }));
        }
    }
    bytes
}

async fn wait_connected(client: &Client) -> Result<()> {
    let mut state = client.state();
    timeout(
        Duration::from_secs(4),
        state.wait_for(|state| {
            matches!(
                state,
                ConnectionState::Connected { .. } | ConnectionState::Disconnected
            )
        }),
    )
    .await??;
    if matches!(*state.borrow(), ConnectionState::Disconnected) {
        return Err(input("connection closed before negotiation").into());
    }
    Ok(())
}

async fn sender(settings: Settings, token: Token) -> Result<()> {
    let client = Client::connect(Options {
        endpoint: settings.endpoint,
        hello: settings.hello(token),
        reconnect: true,
    })?;
    let mut notices = client.notices();
    let mut status = client.state();
    let start = Instant::now();
    let end = start
        .checked_add(settings.duration.unwrap_or(Duration::from_secs(5)))
        .ok_or_else(|| input("duration exceeds the clock range"))?;
    let mut ticks = frames(Duration::from_nanos(
        1_000_000_000_u64.div_ceil(u64::from(settings.fps)),
    ));
    let mut sent_event = None;
    let mut cancelled = false;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = tokio::time::sleep_until(end) => break,
            Ok(notice) = notices.recv() => match notice {
                Notice::EventResult(result) => println!("event result: {result:?}"),
                Notice::ProtocolError(error) => println!("protocol result: {}", error.code),
                Notice::TransportError(kind) => println!("transport: {kind:?}"),
            },
            Ok(()) = status.changed() => println!("connection: {:?}", *status.borrow_and_update()),
            _ = ticks.tick() => {
                let state = status.borrow().clone();
                if let ConnectionState::Connected { welcome, .. } = state {
                    if let Some(grant) = &welcome.field {
                        match client.publish_field(frame(&settings, grant.dimensions()?, start.elapsed().as_secs_f64())) {
                            Ok(_) | Err(SubmitError::Busy | SubmitError::Disconnected) => {}
                            Err(error) => return Err(error.into()),
                        }
                    }
                    if let Some(directional) = settings.event.filter(|_| sent_event.is_none()) {
                        let event = EventTrigger {
                            id: "demo-1".into(), name: "demo.pulse".into(), color: "#FF5522".into(),
                            intensity: settings.intensity, duration_ms: settings.event_ms, priority: None,
                            direction: directional.then_some(sglp_core::RIGHT), spread_degrees: None,
                        };
                        client.trigger_event(event)?;
                        sent_event = Some((Instant::now(), welcome.session_id.clone()));
                    }
                    if !cancelled && sent_event.as_ref().zip(settings.cancel).is_some_and(|((started, session), delay)| {
                        *session == welcome.session_id && started.elapsed() >= delay
                    }) {
                        client.cancel_event("demo-1".into())?;
                        cancelled = true;
                    }
                }
            }
        }
    }
    println!("outbound queues: {:?}", client.queue_stats());
    client.disconnect().await;
    Ok(())
}

fn choose(sessions: &[SessionSnapshot], current: Option<&str>) -> Option<String> {
    let fresh = || {
        sessions.iter().filter_map(|session| {
            session
                .fresh_field()
                .map(|field| (session.welcome.session_id.as_str(), field.eligible_since))
        })
    };
    let selected = match current {
        Some(id) => fresh()
            .find(|(session, _)| *session == id)
            .or_else(|| fresh().next()),
        None => fresh().min_by_key(|(_, since)| *since),
    };
    selected.map(|(id, _)| id.to_owned())
}

async fn receiver(settings: Settings, token: Token) -> Result<()> {
    let server = Server::bind(Config::new(settings.endpoint, token)).await?;
    println!("listening at {}", server.local_addr());
    let mut changes = server.changes();
    let mut selected = None;
    let mut tick = frames(Duration::from_secs(1));
    let stop = async {
        if let Some(duration) = settings.duration {
            sleep(duration).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    let mut previous = HashMap::new();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            _ = &mut stop => break,
            _ = tokio::signal::ctrl_c() => break,
            Ok(()) = changes.changed() => {
                let sessions = server.sessions();
                selected = choose(&sessions, selected.as_deref());
                let _ = server.select_source(selected.as_deref());
            }
            _ = tick.tick() => {
                let sessions = server.sessions();
                let mut next = HashMap::new();
                println!("sessions={}/4 (connection limit 8)", sessions.len());
                for session in sessions {
                    let id = session.welcome.session_id;
                    let delta = session.fields_received - previous.get(&id).copied().unwrap_or_default();
                    println!("{} {:?}: latest sequence {:?}, frames/s {}, active events {}/{}",
                        session.application_id, session.status.state, session.field.as_ref().map(|field| field.sequence), delta,
                        session.events.len(), session.welcome.event_limits.as_ref().map_or(0, |limits| limits.max_active_events));
                    for event in &session.events {
                        println!("  {} {} until +{:?}", event.trigger.id, event.trigger.name, event.expires_at.saturating_duration_since(Instant::now()));
                    }
                    next.insert(id, session.fields_received);
                }
                previous = next;
            }
        }
    }
    server.shutdown().await?;
    Ok(())
}

fn percentile(samples: &[f64], percentile: usize) -> f64 {
    samples
        .get((samples.len().saturating_sub(1) * percentile) / 100)
        .copied()
        .unwrap_or_default()
}

async fn benchmark(settings: Settings) -> Result<()> {
    let token = sglp_server::generate_token()?;
    let server = Server::bind(Config::new(
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
        token.clone(),
    ))
    .await?;
    let client = Client::connect(Options {
        endpoint: server.local_addr(),
        hello: settings.hello(token),
        reconnect: false,
    })?;
    wait_connected(&client).await?;
    let start = Instant::now();
    let end = start
        .checked_add(settings.duration.unwrap_or(Duration::from_secs(15)))
        .ok_or_else(|| input("duration exceeds the clock range"))?;
    let mut ticks = frames(Duration::from_nanos(
        1_000_000_000_u64.div_ceil(u64::from(settings.fps)),
    ));
    let mut observer = server.changes();
    let mut high_water = QueueStats::default();
    let mut latencies = Vec::with_capacity(65_536);
    let mut last_seq = None;
    let mut received = 0;
    let mut submitted = 0;
    let mut busy = 0;
    let timestamp_offset = settings.dimensions.width() * 3;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(end) => break,
            _ = ticks.tick() => {
                let mut rgb = frame(&settings, settings.dimensions, start.elapsed().as_secs_f64());
                let micros = start.elapsed().as_micros() as u64;
                rgb[timestamp_offset..timestamp_offset + 8].copy_from_slice(&micros.to_le_bytes());
                match client.publish_field(rgb) {
                    Ok(_) => submitted += 1,
                    Err(SubmitError::Busy) => busy += 1,
                    Err(error) => return Err(error.into()),
                }
                if let Ok(stats) = client.queue_stats() {
                    high_water.pending_fields = high_water.pending_fields.max(stats.pending_fields);
                    high_water.pending_controls = high_water.pending_controls.max(stats.pending_controls);
                }
            }
            Ok(()) = observer.changed() => {
                if let Some(view) = server.sessions().first() {
                    received = view.fields_received;
                    if let Some(field) = view.fresh_field().filter(|field| Some(field.sequence) != last_seq) {
                        last_seq = Some(field.sequence);
                        let sent = u64::from_le_bytes(field.rgb[timestamp_offset..timestamp_offset + 8].try_into()?);
                        let received_at = field.received_at.duration_since(start).as_micros() as u64;
                        if latencies.len() < latencies.capacity() {
                            latencies.push(received_at.saturating_sub(sent) as f64 / 1000.0);
                        }
                    }
                }
            }
        }
    }
    latencies.sort_unstable_by(f64::total_cmp);
    let elapsed = start.elapsed().as_secs_f64();
    let stats = client.queue_stats()?;
    println!("frames submitted={submitted}, received={received}, busy={busy}, replaced={}, discarded={}, written={}", stats.replaced_fields, stats.discarded_fields, stats.sent_fields);
    println!(
        "payload throughput={:.3} MiB/s, received={:.2} Hz",
        received as f64 * settings.dimensions.payload_len() as f64 / elapsed / 1_048_576.0,
        received as f64 / elapsed
    );
    println!(
        "latency ({} samples): p50={:.3} ms p95={:.3} ms p99={:.3} ms",
        latencies.len(),
        percentile(&latencies, 50),
        percentile(&latencies, 95),
        percentile(&latencies, 99)
    );
    println!(
        "observed queue high water: fields={} controls={}",
        high_water.pending_fields, high_water.pending_controls
    );
    client.disconnect().await;
    server.shutdown().await?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let Some(mode) = args.next() else {
        println!("{USAGE}");
        return Ok(());
    };
    if mode == "--help" || mode == "-h" {
        println!("{USAGE}");
        return Ok(());
    }
    let settings = Settings::parse(args)?;
    if mode == "benchmark" {
        return benchmark(settings).await;
    }
    let token = Token::new(
        env::var("SGLP_TOKEN").map_err(|_| input("SGLP_TOKEN must be provisioned locally"))?,
    )?;
    match mode.as_str() {
        "sender" => sender(settings, token).await,
        "receiver" => receiver(settings, token).await,
        _ => Err(input("unknown mode; use --help").into()),
    }
}
