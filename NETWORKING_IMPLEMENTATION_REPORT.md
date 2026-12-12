# Networking implementation report

## Delivered

- **Client** — asynchronous loopback TCP, authenticated handshake, negotiated field and event limits, one pending field, a 32-entry control FIFO, coalesced connection and source state, event results, heartbeats, and bounded jittered reconnect without replay.
- **Server** — explicitly enabled loopback listener, per-direction sequence validation, bounded connections and sessions, credential rotation and revocation, per-producer latest field and freshness, event deadlines and scoped cancellation, host authorization callbacks, and host-controlled ownership.
- **Discovery** — per-user file registry, user-selected provider, exact-record activation consent, bounded local process activation without shell execution, interprocess coordination, and a credential-store interface with a private-file helper.
- **Demo** — sender patterns, trigger/cancel, receiver counters and active events, and an in-process network benchmark using the production libraries.

The initial proposal remains byte-for-byte unchanged. [Session clarifications](spec/SGLP_V1_SESSION_CLARIFICATIONS.md) settle behavior without changing framing, IDs, JSON payload structure, or coordinates. [Provider discovery](spec/SGLP_PROVIDER_DISCOVERY_V1.md) is a separate experimental contract.

## Verification

The CI matrix builds and tests the workspace on Linux, Windows and macOS, runs the CLI smoke test, and checks Rust 1.85.0 on Linux. Tests cover negotiated and refused handshakes, malformed order, unsupported wire versions, fragmented and concatenated input, incomplete-message timeouts, concurrent sessions, field staleness during heartbeats, queue overflow, event results and scoped cancellation, reconnect and revocation, shutdown, and provider permission, absence, timeout and concurrent activation across processes.

The [Linux benchmark](docs/NETWORKING_BENCHMARK.md) records CPU, process memory, throughput, latency, queue depth and replacement. The slow-reader test holds the TCP peer open without draining field messages, and verifies that the write deadline closes the connection and clears the pending field.

## Limits and follow-up

- The v1 handshake authenticates the client to the listener. It provides no cryptographic server identity. Readiness is TCP reachability and does not establish who owns the port.
- The client uses kernel buffers with requested sizes and cannot withdraw bytes already accepted by TCP. Control FIFO overflow rejects new items, the separate notice channel reports lag, and server snapshots coalesce rapid state changes.
- Provider discovery starts executable files from the per-user registry. Desktop focus, tray behavior, native Windows Registry registration, macOS Launch Services, real profile ACL provisioning, and ScreenGlow's own single-instance behavior require integration and platform validation.
- Loopback tests verify software protocol behavior. There has been no optical, physical-device, or engine interoperability validation. See the [ScreenGlow handoff](SCREENGLOW_INTEGRATION_HANDOFF.md) and [Godot handoff](GODOT_SDK_HANDOFF.md).
