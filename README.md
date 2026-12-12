# ScreenGlow Lighting Protocol

**Experimental**

The game describes the light. ScreenGlow brings it into the room.

SGLP is a hardware-agnostic, language-neutral protocol for spatial lighting from local games and mods. A game describes the light relative to its camera. The receiver maps it into the room and owns device selection, geometry, composition, and brightness.

A **directional lighting field** is a complete RGB8 sRGB grid over the viewing sphere. Its axes are right, forward, and up, with a wrapping rear seam and a single canonical sample at each pole. **Lighting events** are finite overlays that can be omnidirectional or target a cone. Events and continuous fields are independently negotiated.

## Workspace

| Crate | Role |
| --- | --- |
| [sglp-core](crates/sglp-core/) | Transport-independent headers, payloads, sequence validation, and spherical sampling |
| [sglp-client](crates/sglp-client/) | Tokio SDK with a one-slot frame mailbox, bounded controls, and reconnect |
| [sglp-server](crates/sglp-server/) | Embedded loopback listener with authentication, session state, and host-controlled ownership |
| [sglp-discovery](crates/sglp-discovery/) | Optional per-user registration, selection, and opt-in provider launch |
| [sglp-demo](crates/sglp-demo/) | Hardware-free development CLI with sender, receiver, and benchmark modes |

An internal transport crate shares bounded TCP I/O between the client and server. ScreenGlow is the planned first production receiver. The [integration handoff](SCREENGLOW_INTEGRATION_HANDOFF.md) describes how to embed it, and the [Godot handoff](GODOT_SDK_HANDOFF.md) describes a future SDK. The demo validates loopback behavior. Engine integration, optical output, and platform-specific application activation remain separate milestones.

## Protocol and security

The [v1 proposal](spec/SGLP_V1_SPEC.md) defines the wire contract. The [review](spec/SPEC_REVIEW.md), [session clarifications](spec/SGLP_V1_SESSION_CLARIFICATIONS.md), [provider discovery draft](spec/SGLP_PROVIDER_DISCOVERY_V1.md), and [vectors](conformance/README.md) support implementations in other languages.

The server starts when a host enables it and binds to IPv4 loopback. Provision the bearer credential out of band. Provider selection and permission to launch are separate user decisions. See [SECURITY.md](SECURITY.md) for the trust model.

## Build, test, and run

The minimum supported Rust version is 1.85.0.

```sh
cargo build --locked --workspace
cargo test --locked --workspace
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo doc --locked --workspace --no-deps
cargo run --locked -p sglp-demo -- --help
cargo run --locked --release -p sglp-demo -- benchmark --width 128 --fps 60 --pattern multiple
```

The benchmark starts an embedded pair on an ephemeral port with an in-memory token. To run separate CLI processes, provision the same local `SGLP_TOKEN` privately in both environments, start `sglp-demo receiver`, and run `sglp-demo sender --pattern seam --event directional --cancel-after-ms 500`. See [examples](examples/README.md), the [implementation report](NETWORKING_IMPLEMENTATION_REPORT.md), and [benchmark results](docs/NETWORKING_BENCHMARK.md).

See [AGENTS.md](AGENTS.md) and [CONTRIBUTING.md](CONTRIBUTING.md). The workspace is licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
