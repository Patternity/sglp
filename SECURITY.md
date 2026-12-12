# Security

Report vulnerabilities privately through a repository maintainer. Include the affected commit, the impact, and reproduction details. Redact credentials and identifying local data from all materials.

SGLP v1 defines an opt-in IPv4 loopback listener with a local bearer token. A shared token grants permission to connect and does not establish a game identity. A loopback peer can impersonate a provider if it controls the chosen local endpoint. The receiver limits live sockets, parser allocations, write duration, event rates, and outstanding events. The embedding application owns credential storage, provisioning, rotation, and user policy.

Discovery registration and activation are local, per-user operations. Keep the registry and credentials under the owning user's permissions. On Windows choose a root whose inherited ACL meets this requirement. Discovery verifies TCP availability and uses the user's explicit consent before launching a registered executable. See the [provider discovery draft](spec/SGLP_PROVIDER_DISCOVERY_V1.md) for the trust boundary and same-user assumptions.
