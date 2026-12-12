# Godot SDK handoff

A future Godot extension can use `sglp-client` on a dedicated Tokio runtime, or a GDScript implementation can follow the v1 specification and conformance vectors. Prefer an optional integration so a project continues to run when the provider is unavailable.

## Threading and engine API

Expose connect/disconnect and a read-only negotiated state to the game. Publish fields through `Client::publish_field(Vec<u8>)` and map its local enqueue result to an engine enum. Treat Busy, Disconnected and QueueFull as transient. Keep socket I/O off the main and render threads. Transfer field ownership to the worker or copy from a `PackedByteArray` before returning. Keep engine resources on their owning thread. Emit connection, source and event-result signals on the main thread after polling the coalesced connection watch and bounded notice stream.

Resolve a selected provider with `Registry::ready` on a worker, using a user-authorized launch budget. Obtain a credential through the host's pairing mechanism scoped to the provider. Then construct `sglp_client::Options` with that endpoint and a `Hello`, and call `Client::connect` on the runtime. Never ship a credential in an exported project. Disconnect gracefully when the integration node goes away.

## Camera and fields

For Godot's camera-relative coordinates, convert `(local_x, local_y, local_z)` to SGLP `(local_x, -local_z, local_y)`. Transform world directions by the inverse camera rotation first. Verify right, forward and up with the vectors, including a stationary forward light moving left when the camera turns right. Generate rows from north to south and copy one color across each pole row. Use the granted dimensions and frame rate. Tone-map scene-linear or HDR inputs to SDR before encoding RGB8 sRGB.

## Events and validation

Use session-scoped IDs and deliver event results asynchronously. Provide explicit cancellation. Validate mixed, events-only and field-only projects, reconnect without replay, missing provider, seam and pole motion, and a real engine export on every supported desktop platform. The desktop CLI supplies a hardware-free test peer. Engine bindings and export packaging remain future work.
