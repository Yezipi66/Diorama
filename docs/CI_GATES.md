# CI gates

The implementation gates for this repository are fixed. They are recorded here
because until now they existed only in review correspondence — no `.github/`
workflow, `Makefile`, or `justfile` recorded them, so a contributor had no way
to discover them from the repository alone.

Run them in order and stop at the first failure:

```sh
cargo fmt --all -- --check
cargo check --workspace
cargo build --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Also compile the real semantic feature path, which is excluded from the default
workspace build and therefore not covered by any command above:

```sh
cargo test -p haremcore_retrieval --features semantic-onnx --no-run
```

`--no-run` is deliberate: the real-model tests need a caller-supplied model
directory and ONNX Runtime library, so the gate proves the feature path
*compiles* without requiring either.

## Evidence rules

* **Per-binary execution detail is the evidence.** `cargo test --workspace`
  prints one `running N tests` block per test binary. Report those blocks.
* **Aggregate totals are secondary.** A single "N passed" figure hides a binary
  that silently produced zero tests, so a total alone is not acceptable gate
  evidence.
* A test that skips itself (for example because an optional model or a
  permission behavior is unavailable) must say so on stderr rather than pass
  quietly.

## Backend neutrality

`crates/haremcore_store/tests/backend_neutrality.rs` fails the gate if the
storage crate's production sources name a concrete embedding runtime, model
family, or execution provider. Comment-only mentions are printed but do not
fail; they are the early warning that the boundary is drifting.
