# HaremCore — B0 Engineering Baseline

> **This is TASK-0000: engineering skeleton verification, NOT a business feature task.**

A minimal Cargo workspace whose only purpose is to prove the toolchain and
development loop work before any HaremCore business logic is written.

## What this proves
1. Rust workspace compiles.
2. `cargo test` runs (unit + integration + golden).
3. CLI binary starts and dispatches commands.
4. serde JSON parsing works against a minimal fixture.
5. Golden / fixture testing methodology is viable.
6. Executor (Claude) can submit stable Rust.
7. Code Reviewer (Hermes) can review it.

## Layout
```
haremcore_b0/
├── Cargo.toml                      # workspace (2 crates, resolver 2)
├── rust-toolchain.toml             # pinned stable + rustfmt + clippy
├── crates/
│   ├── haremcore_core/             # library: dispatch + serde smoke fixture
│   │   ├── src/lib.rs
│   │   └── tests/
│   │       ├── smoke_parse.rs      # integration: parse bundled fixture
│   │       ├── golden.rs           # golden/snapshot methodology
│   │       ├── fixtures/smoke.json
│   │       └── golden/expected_smoke.txt
│   └── haremcore_cli/              # binary `haremcore`
│       └── src/main.rs
```

## Run
```bash
cargo build
cargo test
cargo fmt --check
cargo clippy -- -D warnings

cargo run -p haremcore_cli -- --help
cargo run -p haremcore_cli -- --version
cargo run -p haremcore_cli -- hello
cargo run -p haremcore_cli -- parse '{"name":"x","value":7,"tags":["a"]}'
cargo run -p haremcore_cli -- parse '{ bad json'   # clear error, exit code 2
```

## Explicitly NOT in B0
No character card, no memory, no composer, no LLM provider, no slash command,
no world/scene/runtime logic, no frontend, no complex dependencies
(only `serde` + `serde_json`). CLI arg handling uses `std::env` — no clap.

## Dependencies
- `serde` (derive)
- `serde_json`

That's it.
