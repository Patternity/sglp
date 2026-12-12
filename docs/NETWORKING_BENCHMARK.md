# Linux loopback benchmark

Measured on Linux x86_64 (kernel 7.0.0-44-generic), AMD Ryzen 7 7700X, Rust 1.97.1. The release build ran both production libraries on one Tokio thread. A producer generated three moving colored sources for 20 seconds at 128×64 RGB8 and a configured 60 Hz. The process CPU and resident memory were collected with GNU time.

```sh
cargo build --locked --release -p sglp-demo
/usr/bin/time -v target/release/sglp-demo benchmark --width 128 --fps 60 --pattern multiple --duration 20
```

| Metric | Measurement |
| --- | ---: |
| Receiver frame rate | 59.89 Hz |
| Payload throughput | 1.404 MiB/s |
| Frames submitted / completely written / received | 1,201 / 1,198 / 1,198 |
| Pending frames replaced / discarded during sampling | 2 / 0 |
| Submissions rejected as busy | 0 |
| Observed pending depth, fields / controls | 1 / 0 |
| Latency p50 / p95 / p99 | 6.440 / 14.160 / 15.171 ms |
| Combined user / system CPU | 0.34 / 0.05 s |
| Average share of one CPU from those times | 1.95% |
| Peak RSS | 3,380 KiB |

Latency starts at publication and ends upon receipt of the complete frame. It includes mailbox and pacing time, excludes field generation, and uses an in-band probe stored outside the pole rows. Payload throughput excludes headers. One submitted frame was outstanding at the sampling boundary.

## Stalled receiver

The release-mode `slow_reader_cannot_accumulate_frames_and_closes_on_stalled_write` loopback test uses a receiver that negotiates 128×64 at 60 Hz, continues sending heartbeat messages and leaves inbound field bytes unread. It bursts 100 publications before yielding, then attempts a publication approximately every 4 ms. This intentionally exceeds the sending cap.

The measured run kept at most one pending frame, replaced 159 frames, completely handed five frames to TCP, and discarded two on transport failure. It disconnected after 339 ms with a write timeout under the configured 250 ms budget per frame. The pending fields and controls were both zero after disconnect. Peak test-process RSS was 3,480 KiB. CPU time rounded to 0.00 seconds at GNU time's precision. Frames handed to TCP under this test were never confirmed as read by the peer.

Run the scenario with `cargo test --locked --release -p sglp-server --test loopback slow_reader -- --nocapture`. Kernel TCP buffer behavior and performance vary by platform. These are software loopback measurements.
