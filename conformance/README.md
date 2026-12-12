# SGLP v1 conformance vectors

[vectors/v1.json](vectors/v1.json) is UTF-8 JSON with one top-level object. The vectors draw on the normative definitions and reference cases in sections 3–7 and 12 of the [v1 proposal](../spec/SGLP_V1_SPEC.md).

| Array | How to consume it |
| --- | --- |
| `headers` | Decode each `hex` as exactly 16 wire bytes. Compare `type`, `length`, and `sequence` for success, or the named `error` category for failure. Feed the two wrap headers consecutively starting at sequence 4294967295. |
| `control` | Use the numeric `type` as the header message ID. Serialize `json` directly to a UTF-8 object or pass the exact UTF-8 bytes of `raw`. Compare with `valid`. The all-zero HELLO token is fixture data. |
| `fields` | Repeat `rgb` exactly `width × height` times in row-major order. Compare byte count with `length`. Removing or adding one byte must fail for the specified resolution. |
| `coordinates16x8` | Map each canonical `direction` to `uv` on a 16×8 grid. Compare with a tolerance of 1e-10 for double-precision implementations. |
| `cameraRotations` | Rotate the camera right by `yawRightDegrees` while the source remains stationary. Compare the resulting direction to `after` and map it to `uv16x8`. |

Error strings label semantic categories for test harnesses. They are distinct from the on-wire ERROR codes.
