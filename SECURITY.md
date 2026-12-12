# Security

Report vulnerabilities privately through a repository maintainer. Include the affected commit, the impact, and enough detail for a maintainer to reproduce the issue. Redact credentials and identifying local data from all materials.

SGLP v1 defines an opt-in IPv4 loopback listener with a local bearer token. A shared token grants permission to connect and does not establish a game identity. Future transport code owns token storage, rotation and revocation, live connection limits, deadlines, and user policy. The Rust core validates wire framing and payloads and exposes a redacted token debug representation. Transport errors should use stable codes and omit raw payloads and credentials.
