# ScreenGlow integration handoff

Embed `sglp-server` in the existing ScreenGlow process and use its Tokio runtime. An application without Tokio can run a dedicated runtime on a worker thread and forward coalesced state to its engine.

## Listener lifecycle and authorization

After the user enables SGLP, provision a credential using the platform's user-only credential store or a file with user-only permissions. On first setup, `sglp_server::generate_token()` creates a random token.

```rust
use sglp_core::{Token, DEFAULT_ENDPOINT};
use sglp_server::{Config, Server};

async fn open_listener(token: Token) -> std::io::Result<Server> {
    let endpoint = DEFAULT_ENDPOINT.parse().expect("valid default endpoint");
    let mut config = Config::new(endpoint, token);
    config.authorize = Some(std::sync::Arc::new(|id, _name| id.starts_with("org.example.")));
    Server::bind(config).await
}
```

The callback illustrates receiver-owned metadata filtering. An application ID is self-declared; the token is the credential. An unrestricted callback can be omitted. Disable event grants via `config.events = None` or deny individual validated triggers via `config.admit_event`. Keep callbacks short and free of GUI or lighting-thread waits. Revoke a session with `server.revoke_session(id)`, rotate or disable credentials with `server.replace_credential(Some(token))` or `None`, and stop the listener with `server.shutdown().await`. Rotation closes existing sessions and clears their events.

## Native base source and fallback

Use `server.changes()` as a coalesced notification and `server.sessions()` for a bounded snapshot in authorization order. Choose ownership on the ScreenGlow side. Use `server.select_source(Some(id))` to publish that choice or `None` to clear it. A selected session remains inactive until its field is fresh. `SessionSnapshot::fresh_field()` checks age against the negotiated monotonic deadline.

```rust
fn selected_field(server: &sglp_server::Server, id: &str) -> Option<sglp_server::ReceivedField> {
    server.sessions().into_iter()
        .find(|session| session.welcome.session_id == id)
        .and_then(|session| session.fresh_field().cloned())
}
```

Implement the three source modes from the original proposal. Keep a healthy Automatic owner, choose the first eligible producer initially, and use authorization order for fresh standby promotion. Keep explicit selection sticky. Events-only sessions leave source ownership untouched. When native input becomes stale or disconnects, resume the configured fallback. Start or stop screen capture with the existing engine lifecycle and perform any transition using current fallback data.

## Listener Anchor and Spatial Baking

Place a configurable listener anchor in room settings. Derive forward from the anchor toward the selected display. With upright right, forward, and up vectors, convert each receiver point using the three dot products of its anchor offset. Use the forward equatorial sample at the anchor for base lighting. Game camera motion is already encoded by the producer. Keep room preview orientation independent.

Explore native field input beside `PaletteInput` and `RenderInput` in `crates/screenglow-core/src/spatial.rs`. `sglp_core::RgbField::new(field.dimensions, &field.rgb)` provides a reference sampler. Bake geometry and interpolation taps in the existing plan/cache on geometry, listener basis, grid topology, or receiver capacity changes. Keep frame content, color enhancement, and event animation outside the geometry key. Validate axis, seam and pole behavior against the vectors, and use bake instrumentation under a sustained frame stream.

## Glow Events and composition

Read each session's `events` from the state snapshot. Diff using the pair of session ID and event ID, and reconcile cancellations, expiration, and disconnected sessions while retaining the current base. Candidate adaptation points are `GlowEvent`, `PulseRequest`, and `LampFeedback` in `events.rs`, and `ComposeInput` in `compositor.rs`. Map semantic names to local rules when configured, apply direction using the listener basis, and use `EventTrigger::weight` as the reference. Keep manual overrides, final brightness limits and local priority at the compositor.

## Provider registration and background launch

Register the installed executable through a user-facing settings action. The receiver can use the registered endpoint from `SGLP_ENDPOINT` on game activation, subject to local configuration validation.

```rust
use sglp_discovery::{Provider, Registry, Selection};

fn register_provider(executable: std::path::PathBuf, allow_activation: bool) -> std::io::Result<()> {
    let registry = Registry::user()?;
    registry.register(Provider {
        id: "org.patternity.screenglow".into(),
        versions: vec![sglp_core::VERSION],
        endpoint: sglp_core::DEFAULT_ENDPOINT.parse().expect("valid default endpoint"),
        executable,
    })?;
    registry.select(&Selection {
        provider_id: "org.patternity.screenglow".into(),
        allow_activation,
    })
}
```

Use `LaunchOrigin::from_environment()` to distinguish manual launch, system startup and game activation. Game activation requests a background launch without showing a window or taking focus. The application owns the future tray UI, restore-window action, single-instance guard and IPC for subsequent invocations, including a manual invocation during game activation. Keep one listener per instance. Maintain background operation for overlapping game and events-only sessions. Once the last session closes, apply the user's chosen exit or keep-running policy. The SDK leaves provider lifecycle under application control.

Platform profile ACLs, tray behavior, macOS app activation, configuration migration and physical validation belong to the ScreenGlow integration stage.
