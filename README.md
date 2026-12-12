# ScreenGlow Lighting Protocol

**Experimental · v0.1.0**

The game describes the light. ScreenGlow brings it into the room.

SGLP is a hardware-agnostic, language-neutral protocol for real-time spatial lighting from games, mods, and other local applications. A game describes lighting relative to its camera. A receiver maps that description into the room and manages device selection, geometry, composition, and brightness.

A **directional lighting field** is a complete, row-major RGB8 sRGB grid over the viewing sphere. The axes are right, forward, and up. Azimuth wraps at the rear seam, and each pole represents one color. **Lighting events** have finite lifetimes and can target all eligible points or a directional cone. Event permissions are independent of continuous source ownership.

## Architecture and status

- [SGLP v1 proposal](spec/SGLP_V1_SPEC.md) defines the wire contract. The [technical review](spec/SPEC_REVIEW.md) records interpretation choices and open questions.
- [sglp-core](crates/sglp-core/) provides framing, incremental decoding, sequence tracking, typed control payloads, and directional sampling. It uses no sockets, async runtime, or device APIs.
- [Conformance vectors](conformance/README.md) are language-neutral and can be consumed without Rust.

ScreenGlow is the planned first receiver. ScreenGlow support, network client and server crates, and engine interoperability are pending. Future work can add Rust SDK layers, language bindings, and engine SDKs around the same wire contract. Independent receivers and SDKs can implement the specification directly.

## Security model

The proposed server is opt-in and binds only to IPv4 loopback, with `127.0.0.1:47680` as the default. HELLO carries a local bearer credential. A future server owns credential validation and revocation, session limits, event admission, and user policy. See [SECURITY.md](SECURITY.md).

## Build and test

Rust 1.85.0 is the minimum supported version. The lockfile fixes the dependencies checked at that version.

```sh
cargo build --locked --workspace
cargo test --locked --workspace
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo doc --locked --workspace --no-deps
cargo run --locked -p sglp-core --example uniform_field
```

See the [contributor guide](AGENTS.md) and [contribution workflow](CONTRIBUTING.md). The project is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
