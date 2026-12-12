# Implementation report

## Delivered

- Independent Cargo workspace with the experimental `sglp-core` crate and MIT OR Apache-2.0 licensing.
- The supplied v1 specification preserved in `spec/`, with a separate review of framing, negotiation, coordinates, events, and lifecycle ambiguities.
- A 16-byte binary codec, bounded incremental decoder, wrapping sequence tracker, typed control messages, and validation of capabilities, field grants, and event limits.
- RGB8 field validation, canonical spherical grid conversion, pole-aware and seam-wrapping sampling, and reference angular event weights.
- Language-neutral conformance vectors, an offline example, and a ScreenGlow integration handoff.

## Verification

The local Linux checks cover formatting, Clippy, rustdoc, and tests on stable and the Rust 1.85.0 MSRV. The test suite checks independent headers and payloads, all split points in a concatenated stream, the sequence wrap boundary, duplicate JSON keys, field dimensions and lengths, coordinate round trips, seam and pole behavior, invalid events, and frame buffer limits. The offline example produces the 400-byte reference frame. GitHub Actions defines the same stable checks on Linux, Windows, and macOS and a Linux MSRV job.

## Integration status

This milestone provides protocol building blocks. The future session layer handles ordering and direction policy, credentials, timers, event admission, and source ownership. The core uses Serde JSON's finite numeric representation and nesting limit for untrusted payloads. Networking and optical output require separate acceptance testing. The original source path in ScreenGlow was unavailable, so the review and implementation used the specification supplied at the workspace root.
