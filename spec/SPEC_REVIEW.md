# SGLP v1 technical review

The original proposal is preserved byte for byte from the copy supplied at the workspace root. The referenced ScreenGlow path was unavailable.

| Area | Finding and initial implementation |
| --- | --- |
| Framing and registry | Sections 3 and 4 agree on offsets, little-endian integers and IDs. Check the header, payload bound and expected sequence before allocating a body. Framing errors terminate the decoder. Section 13 requires matching binary and JSON versions. |
| Authentication | HELLO validates the specified default token representation. Comparison, timeouts, storage and revocation belong to the transport. The proposal does not define alternate token representations. |
| Negotiation | Unknown requested capabilities can be ignored, and WELCOME can grant only known requested capabilities. WELCOME must supply settings for every granted capability. Explicit JSON null is rejected for optional known fields because the proposal specifies omission or a typed value. |
| Payloads | Exact LIGHT_FIELD length requires negotiated dimensions. Check duplicate keys recursively, including inside ignored fields. Sections 3 and 7 leave the lexical grammar of machine-readable identifiers open. Require nonempty strings without imposing a fixed registry. |
| Coordinates | The formulas match the reference vectors. At the poles azimuth is undefined, so use column zero. A 90° right camera turn moves a stationary forward source to the left. Interpolate the encoded sRGB samples. |
| Events | The default priority of 1 can exceed a negotiated limit of 0. Validate the effective priority against the grant without silently clamping. Treat a spread of exactly 360° as omnidirectional, including at the anchor. The transition from a spread just below 360° is deliberate under the specified formula. |
| Lifecycle and resource limits | Handshake ordering, deadlines, eligibility, event ownership and rate limits require a future session layer. The core exposes parsed messages and negotiation checks. Recovering a valid event ID for a semantically invalid event also belongs in that layer. |
| Versioning | Keep numeric IDs, flags and coordinates unchanged. Clarify error classification, extension identifier grammar, and optional-field null handling before freezing v1. |
