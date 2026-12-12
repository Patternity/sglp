# Changelog

## 0.1.0 (experimental)

- Preserve the SGLP v1 proposal and record the initial technical review.
- Add a transport-independent Rust protocol core for v1 wire framing, control payloads, directional fields, and event types.
- Add language-neutral test vectors and cross-platform CI.

## Phase 2 (experimental)

- Add embeddable Tokio client and server libraries, bounded TCP transport, and host-owned source selection.
- Add experimental per-user discovery and opt-in background activation.
- Add a hardware-free demo CLI, loopback and activation tests, and a release-mode networking benchmark.
