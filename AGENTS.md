# Repository Guidelines

## Project Structure

This Rust workspace contains one crate, `crates/sglp-core/`. Its `src/` directory contains the wire codec, typed control payloads, and directional field helpers. Integration tests are in `crates/sglp-core/tests/`. The normative proposal and technical review live in `spec/`, and language-neutral fixtures live in `conformance/vectors/`. Keep networking, async runtimes, engine bindings, and hardware dependencies outside the core.

## Build and Development

Use Rust 1.85 or newer. Run commands from the workspace root.

- `cargo build --locked --workspace` compiles the library.
- `cargo test --locked --workspace` runs unit, integration, and documentation tests.
- `cargo fmt --all --check` checks formatting.
- `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings` checks code and examples.
- `cargo doc --locked --workspace --no-deps` builds API documentation.
- `cargo run --locked -p sglp-core --example uniform_field` runs an in-memory example.

## Coding Style and Tests

Use rustfmt defaults, including four spaces for indentation. Use `snake_case` for functions and modules and `UpperCamelCase` for types. Keep code, comments, tests, and documentation in English. Validate payload bounds before allocation and keep the streaming decoder free of unbounded queues.

Name tests after observable behavior, such as `split_and_concatenated_streams`. Keep unit tests beside their implementation. Exercise protocol behavior in integration tests against the independent vectors. Update vectors when an approved change affects wire compatibility or coordinate handling.

## Commits and Pull Requests

Use imperative English commit subjects and group related changes. Describe behavior and verification in the pull request and link the relevant issue when available. For wire changes, cite the affected section, explain compatibility impact, and include corresponding vectors. Document ambiguities in `spec/SPEC_REVIEW.md` before changing the contract. Keep credentials and machine-local configuration out of Git.
