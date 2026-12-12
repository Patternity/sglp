# Examples

Run the specification's uniform red frame example entirely in memory.

```sh
cargo run --locked -p sglp-core --example uniform_field
```

Run the embedded networking benchmark at the maximum v1 grid and rate.

```sh
cargo run --locked --release -p sglp-demo -- benchmark --width 128 --fps 60
```

After provisioning a shared `SGLP_TOKEN` privately in the two process environments, run the receiver and sender in separate terminals.

```sh
cargo run --locked -p sglp-demo -- receiver
cargo run --locked -p sglp-demo -- sender --pattern pole --event directional --cancel-after-ms 500
```

The receiver reports session counts, negotiated limits, latest field sequences, frame rates and active events. The sender reports event results and queue counters. The [receiver handoff](../SCREENGLOW_INTEGRATION_HANDOFF.md) shows how to embed the same library used by the CLI.
