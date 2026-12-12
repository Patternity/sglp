# ScreenGlow integration handoff

The standalone `sglp-core` crate supplies frame and payload validation, negotiation checks, and reference sampling. The future ScreenGlow integration owns the listener, session state, monotonic clocks, routing, composition, and hardware output. The ScreenGlow source paths below were inspected read-only and should be rechecked before integration.

## Server and source arbitration

Add an opt-in IPv4 loopback server and keep I/O off the lighting thread. Use one `FrameDecoder` per connection and independent sequence tracking for outbound frames. Authenticate HELLO, validate WELCOME against it, set negotiated field dimensions, and send SOURCE_STATUS immediately after WELCOME. Bound connections, parser work, and event queues. Maintain one replaceable complete field per eligible producer and timestamp it at receipt.

Make base-source selection an engine concern. Implement Screen Capture, Native Game Lighting, and Automatic with explicit selection taking precedence. Keep healthy ownership stable, promote eligible fresh standby producers in authorization order, and fall back only to a configured source. Heartbeats update liveness while field age follows the last valid field. Events-only sessions leave capture and base ownership alone. Expose status changes without other clients' identities.

## Listener Anchor and Directional Field Source

Add configurable listener position, height, and yaw to the room settings. Derive forward from the anchor toward the selected display and derive right and up in an upright orthonormal basis. Map each receiver pixel via dot products against that basis. At the anchor, sample the forward equator for base lighting. Verify axis, seam, and pole behavior with the independent vectors before routing any output.

Explore a native field input beside `PaletteInput` and `RenderInput` in `crates/screenglow-core/src/spatial.rs`. Feed the latest RGB8 field directly through a tested adapter or a native sampling path. Keep the viewport camera and screen-derived color enhancement independent of native field orientation and sampling.

## Spatial Baking

Extend the geometry and topology identity associated with `SpatialPlan`, `PlanKey`, and `SpatialCache` where needed. Bake receiver directions, taps, and weights for the listener basis and negotiated grid topology. Rebuild on relevant geometry, basis, topology, or receiver capacity changes. Track bake counters while ingesting thousands of frames at stable geometry, then edit geometry and verify the necessary rebake.

## Glow Events

Review `crates/screenglow-core/src/events.rs` (`GlowEvent`, `PulseRequest`, and `LampFeedback`) and `compositor.rs` (`ComposeInput` and `Compositor::render`) as candidate integration points. Scope outstanding IDs and cancellation to the owning session. Apply timing and admission on a monotonic clock, optionally map semantic names to local rules, and apply directional weights in the shared listener basis. Exclude the anchor from directional targeting and include it for omnidirectional events. Preserve the current live base after expiry, plus local priority, manual overrides, and final brightness rules. Return event admission results without revealing device metadata.

Verify disabled-by-default behavior, handshake failure and revocation, source transitions, bounded queues, and Linux/native Windows interoperability before claiming integration support.
