use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use sglp_client::{Client, ConnectionState, Notice, Options, SubmitError};
use sglp_core::*;
use sglp_server::{generate_token, Config, Server, SessionSnapshot};
use sglp_transport::{configure, Reader, Writer};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::broadcast,
    time::{sleep, timeout, Instant},
};

fn endpoint() -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)
}

fn hello(token: Token, name: &str, directional: bool, events: bool, size: Dimensions) -> Hello {
    let mut capabilities = Vec::new();
    if directional {
        capabilities.push(Capability::DirectionalLighting);
    }
    if events {
        capabilities.push(Capability::Events);
    }
    Hello {
        protocol_version: VERSION,
        application_id: name.into(),
        application_name: name.into(),
        token,
        capabilities,
        field: directional.then_some(FieldRequest {
            width: size.width() as u16,
            height: size.height() as u16,
            format: FieldFormat::Rgb8Srgb,
            target_fps: 60,
        }),
    }
}

fn client(
    server: &Server,
    token: Token,
    name: &str,
    directional: bool,
    events: bool,
    reconnect: bool,
) -> Client {
    Client::connect(Options {
        endpoint: server.local_addr(),
        hello: hello(token, name, directional, events, Dimensions::SUPPORTED[0]),
        reconnect,
    })
    .unwrap()
}

async fn connected(client: &Client) -> Welcome {
    let mut states = client.state();
    let state = timeout(
        Duration::from_secs(5),
        states.wait_for(|state| matches!(state, ConnectionState::Connected { .. })),
    )
    .await
    .unwrap()
    .unwrap();
    let ConnectionState::Connected { welcome, .. } = &*state else {
        unreachable!()
    };
    (**welcome).clone()
}

async fn sessions(
    server: &Server,
    matches: impl Fn(&[SessionSnapshot]) -> bool,
) -> Vec<SessionSnapshot> {
    timeout(Duration::from_secs(5), async {
        let mut changes = server.changes();
        loop {
            let snapshot = server.sessions();
            if matches(&snapshot) {
                return snapshot;
            }
            changes.changed().await.unwrap();
        }
    })
    .await
    .expect("expected session state")
}

async fn control(reader: &mut Reader, socket: &mut TcpStream) -> ControlMessage {
    let (header, bytes) = timeout(Duration::from_secs(5), reader.next(socket))
        .await
        .unwrap()
        .unwrap();
    ControlMessage::decode(header.message_type, bytes).unwrap()
}

fn trigger(id: &str) -> EventTrigger {
    EventTrigger {
        id: id.into(),
        name: "test.flash".into(),
        color: "#ff0000".into(),
        intensity: 1.0,
        duration_ms: 750,
        priority: Some(0),
        direction: None,
        spread_degrees: None,
    }
}

async fn result(notices: &mut broadcast::Receiver<Notice>) -> EventResult {
    timeout(Duration::from_secs(4), async {
        loop {
            if let Notice::EventResult(result) = notices.recv().await.unwrap() {
                return result;
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn negotiated_fields_source_selection_and_staleness() {
    let token = generate_token().unwrap();
    let mut config = Config::new(endpoint(), token.clone());
    config.max_fps = 30;
    let server = Server::bind(config).await.unwrap();
    let first = client(&server, token.clone(), "first", true, false, false);
    let first_id = connected(&first).await;
    assert_eq!(first_id.field.as_ref().unwrap().max_fps, 30);
    let second = client(&server, token.clone(), "second", true, false, false);
    let second_id = connected(&second).await;
    let only_events = client(&server, token, "events", false, true, false);
    let events_id = connected(&only_events).await;
    assert!(server.select_source(Some(&events_id.session_id)).is_err());

    let size = Dimensions::SUPPORTED[0];
    first
        .publish_field(RgbField::uniform(size, [255, 0, 0]))
        .unwrap();
    second
        .publish_field(RgbField::uniform(size, [0, 0, 255]))
        .unwrap();
    sessions(&server, |views| {
        views
            .iter()
            .filter(|view| view.fresh_field().is_some())
            .count()
            == 2
    })
    .await;
    assert!(server
        .sessions()
        .iter()
        .all(|view| view.status.state != SourceState::Active));
    server.select_source(Some(&first_id.session_id)).unwrap();
    let mut state = first.state();
    timeout(Duration::from_secs(2), state.wait_for(|state| matches!(state, ConnectionState::Connected { source, .. } if source.state == SourceState::Active))).await.unwrap().unwrap();
    assert_eq!(server.sessions()[1].status.state, SourceState::Standby);
    let stale = sessions(&server, |views| {
        views
            .first()
            .is_some_and(|view| view.status.state == SourceState::Stale)
    })
    .await;
    assert!(stale[0].fresh_field().is_none());
    second
        .publish_field(RgbField::uniform(size, [0, 255, 0]))
        .unwrap();
    sessions(&server, |views| {
        views
            .get(1)
            .is_some_and(|view| view.fresh_field().is_some())
    })
    .await;
    server.select_source(Some(&second_id.session_id)).unwrap();
    assert_eq!(server.sessions()[1].status.state, SourceState::Active);
    sleep(Duration::from_millis(3300)).await;
    assert_eq!(
        server.sessions().len(),
        3,
        "heartbeats preserve sessions with stale fields"
    );
    assert!(server
        .sessions()
        .iter()
        .all(|view| view.fresh_field().is_none()));
    first.disconnect().await;
    second.disconnect().await;
    only_events.disconnect().await;
    sessions(&server, |views| views.is_empty()).await;
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn events_are_bounded_and_owned_by_their_session() {
    let token = generate_token().unwrap();
    let server = Server::bind(Config::new(endpoint(), token.clone()))
        .await
        .unwrap();
    let alice = client(&server, token.clone(), "alice", false, true, false);
    let bob = client(&server, token, "bob", false, true, false);
    let mut alice_notices = alice.notices();
    let mut bob_notices = bob.notices();
    connected(&alice).await;
    connected(&bob).await;
    assert_eq!(
        alice.publish_field(vec![0; 384]),
        Err(SubmitError::UnsupportedCapability)
    );

    alice.trigger_event(trigger("shared")).unwrap();
    assert_eq!(
        result(&mut alice_notices).await.status,
        EventStatus::Accepted
    );
    alice.trigger_event(trigger("shared")).unwrap();
    assert_eq!(
        result(&mut alice_notices).await.reason.as_deref(),
        Some("duplicate_id")
    );
    bob.cancel_event("shared".into()).unwrap();
    assert_eq!(result(&mut bob_notices).await.status, EventStatus::NotFound);
    bob.trigger_event(trigger("shared")).unwrap();
    assert_eq!(result(&mut bob_notices).await.status, EventStatus::Accepted);
    alice.cancel_event("shared".into()).unwrap();
    assert_eq!(
        result(&mut alice_notices).await.status,
        EventStatus::Cancelled
    );
    let state = server.sessions();
    assert!(state
        .iter()
        .find(|view| view.application_id == "alice")
        .unwrap()
        .events
        .is_empty());
    assert_eq!(
        state
            .iter()
            .find(|view| view.application_id == "bob")
            .unwrap()
            .events
            .len(),
        1
    );
    sessions(&server, |views| {
        views.iter().all(|view| view.events.is_empty())
    })
    .await;

    // On the current-thread runtime the worker cannot drain the FIFO before this loop yields.
    for index in 0..32 {
        alice
            .trigger_event(trigger(&format!("queued-{index}")))
            .unwrap();
    }
    assert_eq!(
        alice.trigger_event(trigger("overflow")),
        Err(SubmitError::QueueFull)
    );
    assert_eq!(alice.queue_stats().unwrap().pending_controls, 32);
    let mut rate_limited = false;
    for _ in 0..32 {
        if result(&mut alice_notices).await.reason.as_deref() == Some("rate_limited") {
            rate_limited = true;
        }
    }
    assert!(rate_limited);
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn refuses_credentials_negotiation_wrong_order_and_version() {
    let token = generate_token().unwrap();
    let mut config = Config::new(endpoint(), token.clone());
    config.directional = false;
    config.authorize = Some(std::sync::Arc::new(|id, _| id != "denied"));
    let server = Server::bind(config).await.unwrap();
    let size = Dimensions::SUPPORTED[0];
    for (request, code) in [
        (
            hello(generate_token().unwrap(), "bad", false, true, size),
            "authentication_failed",
        ),
        (
            hello(token.clone(), "incompatible", true, false, size),
            "policy_denied",
        ),
        (
            hello(token.clone(), "denied", false, true, size),
            "policy_denied",
        ),
    ] {
        let mut socket = TcpStream::connect(server.local_addr()).await.unwrap();
        Writer::default()
            .control(&mut socket, ControlMessage::Hello(request))
            .await
            .unwrap();
        let reply = control(&mut Reader::default(), &mut socket).await;
        assert!(
            matches!(reply, ControlMessage::Error(ErrorMessage { code: actual, fatal: true, .. }) if actual == code)
        );
    }
    let mut socket = TcpStream::connect(server.local_addr()).await.unwrap();
    Writer::default()
        .control(&mut socket, ControlMessage::Heartbeat)
        .await
        .unwrap();
    assert!(matches!(
        control(&mut Reader::default(), &mut socket).await,
        ControlMessage::Error(ErrorMessage { fatal: true, .. })
    ));
    let mut socket = TcpStream::connect(server.local_addr()).await.unwrap();
    let mut bytes = Header {
        message_type: MessageType::Hello,
        payload_length: 0,
        sequence: 0,
    }
    .encode()
    .unwrap();
    bytes[4] = 2;
    socket.write_all(&bytes).await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), socket.read(&mut [0]))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    assert!(server.sessions().is_empty());
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn fragments_coalesce_and_partial_writes_do_not_extend_idle() {
    let token = generate_token().unwrap();
    let server = Server::bind(Config::new(endpoint(), token.clone()))
        .await
        .unwrap();
    let size = Dimensions::SUPPORTED[0];
    let mut socket = TcpStream::connect(server.local_addr()).await.unwrap();
    socket.set_nodelay(true).unwrap();
    let request = ControlMessage::Hello(hello(token, "raw", true, true, size));
    let bytes = encode_frame(MessageType::Hello, 0, &request.encode_payload().unwrap()).unwrap();
    for chunk in bytes.chunks(7) {
        socket.write_all(chunk).await.unwrap();
        tokio::task::yield_now().await;
    }
    let mut reader = Reader::default();
    assert!(matches!(
        control(&mut reader, &mut socket).await,
        ControlMessage::Welcome(_)
    ));
    assert!(matches!(
        control(&mut reader, &mut socket).await,
        ControlMessage::SourceStatus(_)
    ));
    let rgb = RgbField::uniform(size, [9, 8, 7]);
    let first = encode_frame(MessageType::LightField, 1, &rgb).unwrap();
    let invalid_event = encode_frame(
        MessageType::EventTrigger,
        2,
        br#"{"id":"invalid","direction":[]}"#,
    )
    .unwrap();
    let second = encode_frame(MessageType::LightField, 3, &rgb).unwrap();
    socket
        .write_all(&[first, invalid_event, second].concat())
        .await
        .unwrap();
    loop {
        match control(&mut reader, &mut socket).await {
            ControlMessage::SourceStatus(_) => {}
            ControlMessage::EventResult(result) => {
                assert_eq!(result.status, EventStatus::Rejected);
                assert_eq!(result.id, "invalid");
                break;
            }
            message => panic!("unexpected message: {message:?}"),
        }
    }
    let session = sessions(&server, |views| {
        views.first().is_some_and(|view| view.fields_received == 2)
    })
    .await;
    assert_eq!(session[0].field.as_ref().unwrap().sequence, 3);
    let partial = encode_frame(MessageType::EventTrigger, 4, &[b' '; 256]).unwrap();
    socket.write_all(&partial[..17]).await.unwrap();
    sleep(Duration::from_millis(1500)).await;
    socket.write_all(&partial[17..18]).await.unwrap();
    sessions(&server, |views| views.is_empty()).await;
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn reconnects_without_replaying_and_rotation_revokes() {
    let token = generate_token().unwrap();
    let server = Server::bind(Config::new(endpoint(), token.clone()))
        .await
        .unwrap();
    let game = client(&server, token.clone(), "reconnect", true, true, true);
    let first = connected(&game).await;
    game.publish_field(vec![0; 384]).unwrap();
    game.trigger_event(trigger("before")).unwrap();
    sessions(&server, |views| {
        views
            .first()
            .is_some_and(|view| view.fields_received == 1 && !view.events.is_empty())
    })
    .await;
    server.revoke_session(&first.session_id);
    let mut state = game.state();
    timeout(Duration::from_secs(5), state.wait_for(|state| matches!(state, ConnectionState::Connected { welcome, .. } if welcome.session_id != first.session_id))).await.unwrap().unwrap();
    let new = server.sessions();
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].fields_received, 0);
    assert!(new[0].events.is_empty());
    server
        .replace_credential(Some(generate_token().unwrap()))
        .unwrap();
    assert!(server.sessions().is_empty());
    let mut notices = game.notices();
    timeout(Duration::from_secs(5), async {
        loop {
            if matches!(notices.recv().await.unwrap(), Notice::ProtocolError(ErrorMessage { code, .. }) if code == "authentication_failed") { break; }
        }
    }).await.unwrap();
    server.replace_credential(Some(token)).unwrap();
    connected(&game).await;

    let mut socket = TcpStream::connect(server.local_addr()).await.unwrap();
    let valid_token = generate_token().unwrap();
    server
        .replace_credential(Some(valid_token.clone()))
        .unwrap();
    Writer::default()
        .control(
            &mut socket,
            ControlMessage::Hello(hello(
                valid_token,
                "goodbye",
                false,
                true,
                Dimensions::SUPPORTED[0],
            )),
        )
        .await
        .unwrap();
    let mut reader = Reader::default();
    assert!(matches!(
        control(&mut reader, &mut socket).await,
        ControlMessage::Welcome(_)
    ));
    assert!(matches!(
        control(&mut reader, &mut socket).await,
        ControlMessage::SourceStatus(_)
    ));
    server.shutdown().await.unwrap();
    assert!(matches!(
        control(&mut reader, &mut socket).await,
        ControlMessage::Goodbye
    ));
    game.disconnect().await;
}

#[tokio::test]
async fn refuses_extra_sessions_and_times_out_incomplete_handshakes() {
    let token = generate_token().unwrap();
    let mut config = Config::new(endpoint(), token.clone());
    config.max_connections = 2;
    config.max_sessions = 1;
    let server = Server::bind(config).await.unwrap();
    let first = client(&server, token.clone(), "first", false, true, false);
    connected(&first).await;
    let mut busy = TcpStream::connect(server.local_addr()).await.unwrap();
    let request =
        ControlMessage::Hello(hello(token, "busy", false, true, Dimensions::SUPPORTED[0]));
    Writer::default().control(&mut busy, request).await.unwrap();
    assert!(matches!(control(&mut Reader::default(), &mut busy).await,
        ControlMessage::Error(ErrorMessage { code, fatal: true, .. }) if code == "server_busy"));
    let mut idle = TcpStream::connect(server.local_addr()).await.unwrap();
    idle.write_all(b"SG").await.unwrap();
    sleep(Duration::from_millis(50)).await;
    let mut extra = TcpStream::connect(server.local_addr()).await.unwrap();
    let closed = timeout(Duration::from_secs(1), extra.read(&mut [0]))
        .await
        .unwrap();
    assert!(
        closed.as_ref().is_ok_and(|count| *count == 0)
            || closed.is_err_and(|error| error.kind() == io::ErrorKind::ConnectionReset)
    );
    assert!(matches!(control(&mut Reader::default(), &mut idle).await,
        ControlMessage::Error(ErrorMessage { code, fatal: true, .. }) if code == "handshake_timeout"));
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn slow_reader_cannot_accumulate_frames_and_closes_on_stalled_write() {
    let token = generate_token().unwrap();
    let size = Dimensions::SUPPORTED[3];
    let listener = TcpListener::bind(endpoint()).await.unwrap();
    let std::net::SocketAddr::V4(address) = listener.local_addr().unwrap() else {
        unreachable!()
    };
    let silent_reader = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        configure(&socket).unwrap();
        let mut reader = Reader::default();
        assert!(matches!(
            control(&mut reader, &mut socket).await,
            ControlMessage::Hello(_)
        ));
        let mut writer = Writer::default();
        writer
            .control(
                &mut socket,
                ControlMessage::Welcome(Welcome {
                    protocol_version: VERSION,
                    session_id: "1".repeat(32),
                    capabilities: vec![Capability::DirectionalLighting],
                    field: Some(FieldGrant {
                        width: 128,
                        height: 64,
                        format: FieldFormat::Rgb8Srgb,
                        max_fps: 60,
                        stale_after_ms: 500,
                    }),
                    heartbeat_interval_ms: 1000,
                    idle_timeout_ms: 3000,
                    max_payload_bytes: MAX_PAYLOAD_BYTES,
                    event_limits: None,
                }),
            )
            .await
            .unwrap();
        writer
            .control(
                &mut socket,
                ControlMessage::SourceStatus(SourceStatus {
                    state: SourceState::Standby,
                    reason: "awaiting_frame".into(),
                }),
            )
            .await
            .unwrap();
        loop {
            sleep(Duration::from_millis(500)).await;
            if writer
                .control(&mut socket, ControlMessage::Heartbeat)
                .await
                .is_err()
            {
                break;
            }
        }
    });
    let client = Client::connect(Options {
        endpoint: address,
        hello: hello(token, "fast", true, false, size),
        reconnect: false,
    })
    .unwrap();
    let mut notices = client.notices();
    connected(&client).await;
    for _ in 0..100 {
        client.publish_field(vec![0; size.payload_len()]).unwrap();
    }
    let initial = client.queue_stats().unwrap();
    assert_eq!(initial.pending_fields, 1);
    assert_eq!(initial.replaced_fields, 99);
    let start = Instant::now();
    loop {
        sleep(Duration::from_millis(4)).await;
        let stats = client.queue_stats().unwrap();
        assert!(stats.pending_fields <= 1);
        if matches!(*client.state().borrow(), ConnectionState::Disconnected) {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(7),
            "stalled write must time out"
        );
        client.publish_field(vec![0; size.payload_len()]).unwrap();
    }
    assert!(matches!(
        notices.try_recv().unwrap(),
        Notice::TransportError(io::ErrorKind::TimedOut)
    ));
    let final_stats = client.queue_stats().unwrap();
    assert!(final_stats.discarded_fields >= 1);
    assert_eq!(final_stats.pending_fields, 0);
    eprintln!("slow reader after {:?}: {final_stats:?}", start.elapsed());
    silent_reader.abort();
}
