# ScreenGlow Lighting Protocol (SGLP)

**Version:** 1.0  
**Status:** Proposed implementation specification  
**Scope:** Local game-to-ScreenGlow lighting integration

The key words MUST, MUST NOT, SHOULD and MAY describe normative requirements. This specification defines the wire contract and observable behavior, not an implementation of the protocol. It does not claim that existing ScreenGlow code already supports these interfaces.

## 1. Purpose and design principles

SGLP allows games, game mods and other authorized local applications to supply lighting information to ScreenGlow without knowing the user's hardware, room geometry or device protocols.

There are two independent capabilities:

- `directional-lighting`: a continuous, camera-relative, full-sphere lighting field.
- `events`: discrete, finite-duration lighting events with optional directional targeting.

An application MAY use either or both capabilities. Events-only applications MUST NOT take ownership of the continuous lighting source. A game MUST NOT require physical lights to be present in order to run.

ScreenGlow remains responsible for room mapping, geometry, composition, brightness limits, physical output, user overrides and device scheduling. The protocol does not expose BLE addresses, hardware pixel indices, physical device commands, room coordinates or power control to games.

The game supplies lighting intent, not hardware instructions.

### 1.1 Non-goals for v1

Remote networking, device enumeration, hardware configuration, cloud services, game input/control, positional world-space emitters, persistent effects, HDR radiance, per-eye fields and multi-camera blending are outside the v1 contract. They may be considered in later versions. Directional lighting is an artistic ambient-light signal, not a physically complete description of a game world.

## 2. Transport and security

| Parameter | v1 definition |
| --- | --- |
| Transport | TCP byte stream |
| Server | ScreenGlow |
| Client | Game, mod or SDK |
| Default endpoint | `127.0.0.1:47680` (configurable; not a reserved port) |
| Network access | IPv4 loopback only |
| Byte order | Little-endian for binary header integers |
| Control payload | UTF-8 JSON object, without BOM |
| Lighting payload | Uncompressed RGB8 |
| Maximum payload | 65,536 bytes per message |
| Authentication | Local bearer token in HELLO |

The listener MUST be disabled until explicitly enabled by the user. It MUST NOT bind to a non-loopback interface in v1. The default local token MUST contain at least 256 bits of cryptographically generated entropy, encoded as 64 lowercase hexadecimal characters. ScreenGlow MUST generate and store it with user-only access permissions (or the equivalent OS ACL). The SDK obtains it through an explicitly configured local credential mechanism; it MUST NOT embed a shared token in distributed games or write it to logs. Token rotation or revocation MUST close affected sessions. Tokens identify authorization to connect, not a verified game identity.

The user MUST be able to revoke access, disable the listener, and choose whether native sources and events are allowed. A shared token does not isolate different processes running as the same user. Loopback and token authentication are not a sandbox against malicious local software. Remote transport and TLS are not specified by v1.

The server MUST enforce bounded connection counts, buffers, message sizes and event rates. A reference configuration is eight total connections, including unauthenticated connections; four authenticated sessions; and one active continuous producer. Limits MAY be reduced by user policy. The server MUST NOT expose device metadata to clients merely because they authenticate.

## 3. Wire framing

Every message consists of a 16-byte binary header followed immediately by exactly `payload_length` bytes. No separator, compression or padding is used.

| Offset | Size | Type | Field | Value |
| ---: | ---: | --- | --- | --- |
| 0 | 4 | bytes | magic | ASCII `SGLP` (`53 47 4C 50`) |
| 4 | 1 | u8 | version | `1` |
| 5 | 1 | u8 | message_type | See section 4 |
| 6 | 2 | u16 LE | flags | `0`; reserved |
| 8 | 4 | u32 LE | payload_length | `0..65536` |
| 12 | 4 | u32 LE | sequence | Per-direction message counter |

Each direction starts its sequence at zero with its first message and increments by one for every transmitted message, modulo 2^32. Sequence numbers are diagnostic and framing-order identifiers, not frame timestamps, event IDs, or delivery acknowledgments. Receivers MUST accept wraparound and MUST reject an unexpected sequence. A reconnect creates a new sequence space. SDKs assign sequence numbers when serializing messages for transmission, not when publishing an in-memory frame that may later be discarded.

TCP may split or combine messages arbitrarily. Receivers MUST read the complete header and declared payload, validate lengths before allocating, and handle partial reads and EOF. A malformed header, nonzero reserved flags, unknown message type or invalid sequence is fatal; do not scan arbitrary stream bytes for another magic marker. A receiver MAY send ERROR when safe and then close. JSON MUST be a single object, with valid UTF-8, no duplicate keys and finite numeric values. Unknown JSON fields MAY be ignored; unknown capabilities MUST NOT be silently granted.

## 4. Message registry

| ID (hex) | Message | Direction | Payload |
| --- | --- | --- | --- |
| 01 | HELLO | C → S | JSON |
| 02 | WELCOME | S → C | JSON |
| 03 | LIGHT_FIELD | C → S | Binary |
| 04 | EVENT_TRIGGER | C → S | JSON |
| 05 | EVENT_CANCEL | C → S | JSON |
| 06 | HEARTBEAT | Both | Empty |
| 07 | GOODBYE | Both | Empty |
| 08 | ERROR | Both | JSON |
| 09 | EVENT_RESULT | S → C | JSON |
| 0A | SOURCE_STATUS | S → C | JSON |

The header message type is authoritative. JSON payloads do not repeat it. Unless explicitly stated, messages are valid only after successful handshake. HEARTBEAT and GOODBYE have `payload_length = 0`.

### 4.1 HELLO (0x01)

The client MUST send HELLO as its first message. Authentication and handshake MUST finish within three seconds after connection establishment. Example (the token is an illustrative placeholder):

```json
{
  "protocolVersion": 1,
  "applicationId": "org.example.game",
  "applicationName": "Example Game",
  "token": "<64 lowercase hex characters>",
  "capabilities": ["directional-lighting", "events"],
  "field": {
    "width": 32,
    "height": 16,
    "format": "rgb8-srgb",
    "targetFps": 30
  }
}
```

Required: `protocolVersion` (integer, exactly 1), `applicationId` (1–128 printable ASCII characters), `applicationName` (1–128 Unicode characters, no control characters), `token`, and `capabilities` (nonempty array of unique strings, at most eight entries, each at most 64 ASCII characters). IDs are self-declared; neither field is proof of software identity. `field` is required when requesting `directional-lighting` and MUST be absent otherwise.

The only v1 field format is `rgb8-srgb`; permitted dimensions are 16×8, 32×16, 64×32 and 128×64. `targetFps` is an integer from 1 to 60. The server either accepts the requested dimensions or selects a supported pair. The SDK MUST be able to generate/resample the agreed field or disconnect. A session's dimensions and format are immutable; renegotiation requires reconnecting.

### 4.2 WELCOME (0x02)

After authorization, the server sends exactly one WELCOME. Example:

```json
{
  "protocolVersion": 1,
  "sessionId": "c23d6dc6bda24bd9b4e5e95c49953094",
  "capabilities": ["directional-lighting", "events"],
  "field": {
    "width": 32,
    "height": 16,
    "format": "rgb8-srgb",
    "maxFps": 30,
    "staleAfterMs": 500
  },
  "heartbeatIntervalMs": 1000,
  "idleTimeoutMs": 3000,
  "maxPayloadBytes": 65536,
  "eventLimits": {
    "maxDurationMs": 10000,
    "maxEventsPerSecond": 10,
    "maxActiveEvents": 32,
    "maxPriority": 2
  }
}
```

`sessionId` is a server-generated opaque 32-character lowercase hex identifier, unique among live sessions. Accepted capabilities MUST be a nonempty subset of those requested. Omit `field` or `eventLimits` if the corresponding capability is not granted. `maxFps` MUST be between 1 and the requested target rate, inclusive. `staleAfterMs` MUST be at least `max(500, ceil(3000 / maxFps))` and at most 10000. `heartbeatIntervalMs = 1000`, `idleTimeoutMs = 3000` and `maxPayloadBytes = 65536` in v1. The server may advertise lower positive event limits than the defaults above (priority may be zero). A rejected handshake receives ERROR where safe and closes; it MUST NOT receive WELCOME.

The server sends SOURCE_STATUS immediately after WELCOME. A WELCOME grants capabilities, not continuous source ownership.

## 5. Directional lighting field

### 5.1 Canonical camera frame

All directions use a camera-relative, upright viewing basis:

- **+X:** camera/viewer right.
- **+Y:** camera/viewer forward (into the game scene).
- **+Z:** camera/viewer up.

The SDK converts the game's native coordinates, including handedness and axis order, to this canonical basis. The basis is camera-relative; a source behind the game camera has negative Y. Games compute the lighting field in the current camera orientation before transmission. ScreenGlow does not need game-world position, orientation quaternions, FOV or depth to interpret v1 fields. Camera roll or pitch, when relevant to the desired effect, is reflected by the producer in the field values; ScreenGlow's room basis remains upright by default.

For a nonzero canonical direction `(x, y, z)`:

```text
azimuth   = atan2(x, y)
elevation = atan2(z, hypot(x, y))
```

Azimuth zero is forward, +90 degrees is right, -90 degrees is left, and ±180 degrees is behind. Elevation +90 degrees is up; -90 degrees is down. Normalize azimuth to `[-pi, pi)`.

### 5.2 Grid topology and encoding

For negotiated width `W` and height `H`, the samples are arranged as an equirectangular spherical lattice, with row zero at the north pole. The azimuth seam wraps; the two poles are inclusive.

```text
azimuth(i)   = -pi + 2*pi*i/W       for i = 0 .. W-1
elevation(j) =  pi/2 - pi*j/(H-1)   for j = 0 .. H-1

direction(i,j) = (
    cos(elevation(j))*sin(azimuth(i)),
    cos(elevation(j))*cos(azimuth(i)),
    sin(elevation(j))
)
```

Pole rows MUST contain identical colors across all columns. Receivers MUST use column zero as the canonical pole sample if a producer violates that rule; they MAY report the violation. There is no duplicate seam column. For a normalized direction, the continuous sample coordinates are:

```text
u = ((azimuth + pi) * W / (2*pi)) mod W
v = clamp((pi/2 - elevation) * (H-1) / pi, 0, H-1)
```

Use bilinear interpolation, wrapping horizontally and clamping vertically, with pole rows treated as one color. v1's reference interpolation is in normalized encoded sRGB channel values; this is an artistic color field, not a linear-light energy integral. Later composition, user grading and hardware transfer are separate. A server MAY resample to its internal grid but MUST preserve canonical directions and pole/seam behavior.

### 5.3 LIGHT_FIELD (0x03)

Payload contains exactly `W * H * 3` bytes, row-major from top to bottom and left to right, interleaved R, G, B. Each channel is an unsigned byte in `[0,255]`, encoded sRGB. No alpha, intensity channel, timestamp, per-frame dimensions, JSON, compression or padding. Black means no base contribution in that direction; white is full-scale neutral lighting before user limits. Producers MUST tone-map HDR or scene-linear inputs to SDR before encoding. Do not send raw HDR values or claim that RGB8 is an HDR format.

Every frame is complete and independent. There are no deltas or mandatory frame acknowledgments. The server MUST accept only the negotiated size and capability, MUST NOT enqueue stale frame histories, and MUST use the newest valid frame available at the consumer boundary.

| Resolution | Payload | Wire bytes/frame | At 30 Hz | At 60 Hz |
| --- | ---: | ---: | ---: | ---: |
| 16×8 | 384 | 400 | 11.72 KiB/s | 23.44 KiB/s |
| 32×16 | 1536 | 1552 | 45.47 KiB/s | 90.94 KiB/s |
| 64×32 | 6144 | 6160 | 180.47 KiB/s | 360.94 KiB/s |
| 128×64 | 24576 | 24592 | 720.47 KiB/s | 1440.94 KiB/s |

These rates include SGLP headers, but exclude TCP/IP and OS overhead. Recommended starting mode: 32×16 at 30 Hz. Native receiver resolution and BLE update rates are independent of the wire field.

## 6. Lighting events

Events are orthogonal to the continuous source and may overlay native game lighting, ordinary screen capture or another locally selected base. A client's ability to submit an event depends on its capability grant and current user policy, not on owning the base source.

### 6.1 EVENT_TRIGGER (0x04)

```json
{
  "id": "damage-1042",
  "name": "player.damage",
  "color": "#FF0000",
  "intensity": 0.8,
  "durationMs": 500,
  "priority": 2,
  "direction": [1.0, 0.0, 0.0],
  "spreadDegrees": 90
}
```

| Field | Requirement | Meaning |
| --- | --- | --- |
| `id` | Required; 1–64 printable ASCII characters | Session-scoped event identifier |
| `name` | Required; 1–96 printable ASCII characters | Semantic event name, e.g. `player.damage` |
| `color` | Required; `#RRGGBB` (hex, case-insensitive) | Requested SDR event color |
| `intensity` | Required; finite number 0–1 | Requested blend strength |
| `durationMs` | Required; integer 1–10000, within granted limit | Total lifetime from server acceptance |
| `priority` | Optional integer 0–2; default 1 | Relative game event priority |
| `direction` | Optional; array of exactly 3 finite numbers in [-1,1], nonzero length | Camera-relative target direction, normalized by receiver |
| `spreadDegrees` | Optional with direction; finite number in (0,360], default 90 | Full angular width of target cone |

Without direction, the event targets all points permitted by local event routing. `spreadDegrees` without `direction` is invalid. With direction, evaluate each receiver point's canonical direction from the room listener anchor (section 8). For angular separation `theta` and half-width `a = spreadDegrees/2`, the reference weight is 1 inside the inner half-width and smoothly falls to 0 at the outer boundary:

```text
a = radians(spreadDegrees / 2)
t = clamp((theta - a/2) / (a/2), 0, 1)
weight = 1 - t*t*(3 - 2*t)
```

A spread of 360 degrees is omnidirectional (weight 1). A point exactly at the anchor has no defined direction and is excluded from directional targeting; it remains eligible for omnidirectional events. A local policy MAY override routing or use the semantic name to select a user-defined Glow Event instead. The reference requested effect is a solid color blended into the live base by `intensity * weight` for the event lifetime. Local fade, priority, cooldown, visibility and safety rules may further constrain this; no optical delivery is promised.

The server uses a monotonic local clock for event lifetime. The game cannot supply a future start time or prolong an active event indefinitely. A lower/equal priority event may be suppressed or coalesced by the existing compositor; higher game priority MUST NOT override local user priority, manual overrides or master brightness. Semantic event mappings MAY replace requested color, intensity, duration and targeting within local limits. Client brightness requests never bypass hardware or user limits.

Event IDs MUST be unique among outstanding events in a session. A duplicate active ID is rejected and MUST NOT extend its lifetime. Clients SHOULD use monotonically increasing IDs without reuse during a session. The server need not retain completed IDs forever; the SDK MUST NOT automatically replay triggers on reconnect or ambiguous delivery.

### 6.2 EVENT_CANCEL (0x05)

```json
{"id":"damage-1042"}
```

Only the owning session may cancel an event. Cancel removes that session's event contribution, subject to local fade behavior. It never cancels local user events or another session's events. Expiry or cancellation returns to the current base color, not a historical snapshot.

### 6.3 EVENT_RESULT (0x09)

```json
{"id":"damage-1042","operation":"trigger","status":"accepted"}
```

`operation` is `trigger` or `cancel`. Trigger status is `accepted`, `suppressed` or `rejected`. Cancel status is `cancelled`, `not_found` or `rejected`. Optional `reason` is a short machine-readable string, e.g. `rate_limited`, `priority`, `cooldown`, `no_targets`, `policy`, `duplicate_id`, `invalid_payload` or `capacity`. The server sends a result for each syntactically valid request with a valid ID. If the ID cannot be parsed, use ERROR. `accepted` means accepted by the event subsystem, not necessarily displayed or completed. No hardware acknowledgments or event completion notifications are required in v1. Results must not reveal physical device identities or room geometry.

## 7. Session lifecycle and source arbitration

### 7.1 HEARTBEAT, GOODBYE and ERROR

Both peers SHOULD send an empty HEARTBEAT after one second without sending any other message. Any valid inbound message counts as liveness. If no valid message arrives for three seconds, close the session. A heartbeat does not refresh the age of a lighting field. GOODBYE is an optional graceful close notification; EOF is equivalent to disconnect for cleanup.

ERROR payload:

```json
{"code":"invalid_payload","message":"Unexpected field length","fatal":true}
```

`code` is a machine-readable identifier, `message` is an optional human-readable string of at most 256 characters, and `fatal` is a required boolean. Standard codes: `unsupported_version`, `authentication_failed`, `handshake_timeout`, `invalid_header`, `invalid_payload`, `unsupported_capability`, `policy_denied`, `rate_limited`, `server_busy`, `internal_error`. Fatal errors close the connection; malformed framing, authentication failure, wrong session order and invalid LIGHT_FIELD length are fatal. Nonfatal errors leave the session usable. Do not reflect tokens, arbitrary payload contents or private user details in errors. An ERROR message MUST NOT itself cause another ERROR reply.

### 7.2 User source modes

ScreenGlow exposes at least three modes:

| Mode | Behavior |
| --- | --- |
| Screen Capture | Use the locally configured screen source. Native frames do not replace it. |
| Native Game Lighting | Use the selected eligible native producer when fresh; otherwise no native base contribution (local policy may explicitly configure a fallback). |
| Automatic | Prefer an eligible native producer with a fresh field; otherwise resume the user's configured non-native base source. |

For Automatic, the recommended fallback is ordinary screen capture. If screen capture was not the user's configured base, do not silently enable it. Independent events, local emitters, manual overrides and audio remain subject to user settings during fallback. An events-only session never changes the base source or stops screen capture.

At most one continuous producer owns native base output. The user's explicit selection takes precedence. Otherwise Automatic grants ownership to the first authorized eligible producer that delivers a fresh valid field, using server receive order; later producers stay in standby. A healthy active source MUST NOT be silently preempted by a newly connected game. On disconnect, stale data or revoked eligibility, select the next eligible producer with fresh data by earliest authorization order, or fall back. Explicitly selected sources do not silently switch to another application. Reconnection is a new session and cannot steal healthy ownership.

### 7.3 SOURCE_STATUS (0x0A)

Example:

```json
{"state":"active","reason":"automatic"}
```

`state` is `active`, `standby`, `stale` or `disabled`. `reason` is a short machine-readable string, e.g. `automatic`, `selected`, `other_source_active`, `awaiting_frame`, `field_timeout`, `user_mode`, `events_only`, `policy`. Send after WELCOME and on changes. `active` means this client's fresh field is the selected native base; it does not promise a connected lamp. Events-only sessions receive `disabled` / `events_only`. No details about other clients are required.

### 7.4 Stale frames, reconnect and fallback

Measure frame age from receipt of the latest complete valid LIGHT_FIELD, using the server's monotonic clock. If age exceeds negotiated `staleAfterMs`, the field MUST cease to be an eligible base source even if the TCP connection remains alive. Do not hold stale game lighting indefinitely. A new complete frame can restore eligibility, subject to arbitration.

On loss of a source, release ownership, discard its queued frames and cancel its session-owned events on disconnect or revocation. A stale field alone does not cancel independent finite events. ScreenGlow SHOULD transition smoothly to the current fallback base (recommended 150–250 ms, subject to user configuration); do not change manual overrides or power state. Native source activation SHOULD stop unnecessary physical screen capture once the new source is ready; fallback restarts it when needed. No black gap is required when a fallback frame is available, but stale native data MUST NOT become the persistent fallback.

SDKs SHOULD reconnect asynchronously with bounded exponential backoff and jitter (e.g. 250 ms to 5 s). Reconnect negotiates a new session. Old frames and event queues MUST NOT be replayed. A game MUST continue normally when ScreenGlow is absent or rejects a connection.

## 8. Mapping game directions into a physical room

SGLP transmits directions, not distances. ScreenGlow MUST transform its receiver geometry into the same canonical viewing basis before evaluating a native field or directional event.

The room mapping uses a **listener anchor** `A` and an upright orthonormal viewing basis `R,F,U`:

- `R`: physical right as seen by the player facing the selected display.
- `F`: physical forward from the listener toward the selected display (not the monitor's outward-facing emission direction).
- `U`: physical up, normally world +Z.

The default listener anchor SHOULD be the room center at a documented configurable viewing height, oriented to face the selected display. If the horizontal forward direction is undefined, use the display's viewing orientation or the last valid configured basis. Users SHOULD be able to adjust the anchor and yaw to match their actual seat. The mapping is shared by native field sampling and directional events. The physical display's own projection conventions need not change.

For a receiver pixel at room position `P`:

```text
delta = P - A
canonical = (dot(delta,R), dot(delta,F), dot(delta,U))
```

Sample the directional field using section 5. For `P = A`, use the forward equatorial sample for the base field; directional events exclude the undefined direction. Receiver distance is not inferred from the transmitted field; optional local distance attenuation is a user-controlled artistic effect. Native field orientation must not rotate with the room preview camera. Hardware order is independent of geometry.

The default mapping is conceptual until verified against actual ScreenGlow axis conventions. The implementation MUST use a tested adapter if the existing internal spherical lattice has different pole, seam, row or forward conventions. Do not assume the wire grid is identical to the existing internal representation.

## 9. Integration with ScreenGlow

```text
Game SDK -> bounded SGLP receiver -> latest native field
                                         |
Screen capture / static source ----------+-> Base-source selector
                                              |
                                              v
                                   Baked spatial evaluation
                                              |
                                   Lighting compositor <--- SGLP events
                                              |
                                      Device scheduler
```

The native directional field is a new continuous source, not a new lighting engine. Native fields MUST NOT be converted into a synthetic monitor image and projected back into a sphere. Use the existing directional field abstraction or a compatible adapter and sample only the cells needed by baked mappings.

For each source topology, bake receiver directions, interpolation taps and geometric weights when room geometry, listener basis, native field dimensions or receiver capacities change. A new field frame, game camera rotation already encoded in a frame, audio sample, color grading change or ordinary event MUST NOT invalidate the base geometry plan. Directional event weights may be computed once on event admission (and on relevant room geometry changes), with bounded cost; they are not a reason to rebuild the base plan.

Local sources, audio modulation, explicit events and manual overrides retain the existing compositor semantics and user policy. Screen-derived Color Vibrance MUST NOT be automatically applied to native game fields by the sampler; the game already supplies a curated lighting signal. If native color enhancement is desired, expose it as a separate user-controlled option. Final brightness ceilings always apply. No direct hardware writes from network handlers are allowed.

The UI SHOULD show the selected source, game name, connection status, negotiated field dimensions, received update rate and stale/fallback state. Users can select source mode, enable/disable integration and events, set listener alignment and revoke sessions. A native field preview must follow the actual receiver mappings, not create a second lighting engine.

## 10. Real-time delivery and resource bounds

The SDK MUST never block the game render or gameplay thread on socket I/O. Use a worker with one replaceable pending field. Reliable control messages use a separate bounded FIFO in the worker; give them priority between complete messages. A field in progress cannot be replaced mid-message. Do not promise control latency during a stalled TCP write; close stalled connections (recommended write deadline 250 ms) rather than accumulating arbitrary data. Coalescing applies before sending and after parsing, not to bytes already queued in TCP.

Use TCP_NODELAY for small interactive messages where supported. The sender MUST respect negotiated `maxFps`; the receiver SHOULD coalesce excess fields and MAY close clients that persistently exceed rate limits. The receiver MUST bound its socket/parser work per scheduling interval and publish through a latest-state mailbox, avoiding unbounded work on the lighting thread. Rate-limited events receive a rejection or suppression result rather than forming an unbounded queue. When a control queue is full, the SDK reports backpressure and does not silently claim success. Active-event limits include all outstanding accepted events for that session; the server may apply a stricter global limit.

Network rate, game rendering rate, composition rate, preview rate and hardware update rate are independent. ScreenGlow may consume at 30 Hz even if a game supplies 60 Hz. Device scheduling continues to drop superseded states according to existing rules. TCP provides ordered delivery, not a guarantee of low latency, display delivery or optical response. UDP or other transports require a future explicit protocol revision.

The implementation SHOULD reuse field buffers and avoid per-frame allocation where practical. Measure before optimizing. Logs should contain metadata only (rates, sizes, counters, errors), not authentication tokens or raw field histories by default.

## 11. SDK contract (language-neutral)

The reference SDK SHOULD expose equivalents of:

```text
connect(options) -> asynchronous connection result
publishDirectionalField(rgbBytes) -> local enqueue status
triggerEvent(event) -> local enqueue status / async EVENT_RESULT
cancelEvent(id) -> local enqueue status / async EVENT_RESULT
getConnectionState() -> state
getSourceState() -> state
getNegotiatedFieldFormat() -> dimensions, format, maxFps
disconnect() -> asynchronous completion
```

Publishing a field copies or transfers ownership of its contents into the bounded SDK mailbox; callers must not be required to keep mutable buffers alive indefinitely. Publishing success means local enqueue, not transmission or optical delivery. A disconnected SDK rejects event submissions and discards or rejects transient field submissions; no stale replay. Provide convenience helpers for canonical directions, spherical grid generation and uniform fields. A game may generate its field from engine lights, probes, an environment capture or authored effects; no particular engine technique is mandated. First-person camera orientation is a recommended initial use case, not a protocol restriction.

Initial deliverables: Rust protocol types/codec, local ScreenGlow server, a small reference SDK client, and a Godot or equivalent demonstration. Specific SDK languages beyond the reference client are follow-up work. Engine-specific SDKs must use the same wire contract.

## 12. Conformance vectors and acceptance tests

### 12.1 Binary reference vector

For a 16×8 LIGHT_FIELD at sequence 1, the 384-byte payload contains RGB values in row-major order. A uniform red frame has the following header and body pattern:

```text
53 47 4C 50 01 03 00 00 80 01 00 00 01 00 00 00
FF 00 00 FF 00 00 ... (128 RGB triplets total)
```

Complete message size: 400 bytes. A HEARTBEAT at sequence 2 has header `53 47 4C 50 01 06 00 00 00 00 00 00 02 00 00 00` and no payload. Sequence numbers assume the client's HELLO used zero.

### 12.2 Coordinate reference vectors (16×8)

| Canonical direction | Continuous grid coordinate `(u,v)` |
| --- | --- |
| Forward `(0,1,0)` | `(8,3.5)` |
| Right `(1,0,0)` | `(12,3.5)` |
| Left `(-1,0,0)` | `(4,3.5)` |
| Behind `(0,-1,0)` | `(0,3.5)` |
| Up `(0,0,1)` | Canonical pole `(0,0)` |
| Down `(0,0,-1)` | Canonical pole `(0,7)` |

A field with red forward, blue right, green behind and yellow left MUST produce the same directional correspondence on room receivers around the listener. Rotating a game camera 90 degrees to its right moves a previously forward stationary source to camera-left, not camera-right. Pole interpolation and seam wrapping must remain continuous.

### 12.3 Required acceptance coverage

- Framing: partial headers/payloads, concatenated frames, invalid magic, oversized payload, invalid sequence, wraparound, invalid JSON, reserved flags and unknown message types.
- Handshake: missing/invalid token, unsupported version, timeout, capability subset, dimensions and rate negotiation, disabled listener, token rotation and connection limits.
- Field: exact byte lengths, RGB order, uniform colors, canonical axis vectors, seam/poles, all supported sizes, camera rotation, stale timeout, heartbeat without fields and recovery.
- Arbitration: Screen Capture, Native Game Lighting and Automatic; events-only clients; competing producers; explicit selection; standby promotion; disconnect; no stale replay; fallback and capture lifecycle.
- Events: omnidirectional and directional routing; 360-degree behavior; finite lifetime; duplicate active ID; cancel ownership; priority/rate limits; current-base restoration; manual override and brightness protection.
- Engine: changing thousands of incoming frames at stable geometry causes zero repeated base Spatial Baking after warmup; native input does not run an unnecessary capture pipeline; room edits cause the necessary rebake only.
- Performance: 30/60 Hz input, all field sizes, one and fifty emulated receivers, bounded mailboxes under slow consumer and stalled socket conditions, no blocked game thread, measured CPU/RSS and update rates. One physical LunaLight is sufficient for initial optical testing; emulated links do not establish radio capacity.
- Platform: Linux and native Windows interoperability; identical wire vectors; cross-build and Proton checks are useful but do not replace native Windows validation.

### 12.4 Demonstration scenario

Create a small first-person scene with distinct red, green and blue light sources, a neutral background and a movable camera. Provide a toggle between screen capture and native lighting. Show that a source behind the camera affects a rear room light even when the source is off-screen, and that camera rotation changes directions correctly. Trigger a short directional event and show that the current native field resumes afterward. Support a visible emulated room when physical receivers are absent. Do not require screenshots or screen capture to generate the native field.

## 13. Versioning and implementation status

The wire header major version and JSON `protocolVersion` are both 1 and must agree. Compatible optional JSON fields may be introduced without changing v1 framing, provided ignoring them does not alter required safety or semantics. Changes to required fields, message IDs, binary layout, coordinate conventions, field formats or lifecycle rules require explicit capability negotiation or a new major version. Do not repurpose reserved flags silently.

This proposal selects TCP, the loopback endpoint, a bearer token, the precise spherical lattice, one-producer arbitration, finite event semantics, and the initial limits. These are engineering choices for review, not observations about an already deployed protocol. The existing ScreenGlow implementation has not been inspected or modified as part of drafting this specification. In particular, the room basis adapter, compositor event admission semantics, configuration migration and SDK/server API must be verified during integration. No native game integration or wire interoperability test has yet been performed.
