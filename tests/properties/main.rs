//! Property-based and model-based tests: random input sequences over the
//! whole model alphabet (`arb.rs`), run the way the connection feeds the
//! model (`harness.rs`), with the invariants of `docs/invariants.md`
//! checked after every update (`invariants.rs`); metamorphic and
//! differential checks of the model (`model.rs`) and the layouts
//! (`layout.rs`); configuration reloads as victi-config gives them
//! (`config.rs`); the shell's socket under random and hostile input
//! (`ipc.rs`); proposals that settle against clients that answer late,
//! rounded or out of order (`settle.rs`); tiled windows within their size
//! hints (`hints.rs`); and the minimal cases of what they found
//! (`regressions.rs`).
//!
//! The default case counts keep the target well under 30 s. For a deep run:
//! `METATOR_PROPTEST_CASES=5000 cargo test --release --test properties`.

mod arb;
mod config;
mod harness;
mod hints;
mod invariants;
mod ipc;
mod layout;
mod model;
mod regressions;
mod settle;

use proptest::test_runner::{Config, FileFailurePersistence};

/// The proptest configuration: `cases` by default, or
/// `METATOR_PROPTEST_CASES`.
pub fn config(cases: u32) -> Config {
    let cases = std::env::var("METATOR_PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(cases);
    Config {
        cases,
        // Shrunk cases become named tests in regressions.rs; nothing is
        // written next to the sources.
        failure_persistence: Some(Box::new(FileFailurePersistence::Off)),
        max_shrink_iters: 4096,
        ..Config::default()
    }
}
