//! Property-based and model-based tests (proptest). `regressions.rs`
//! keeps the minimal cases of what they found.

mod ipc;
mod regressions;

use proptest::test_runner::{Config, FileFailurePersistence};

/// The proptest configuration: `cases` by default, or
/// `METATOR_PROPTEST_CASES`.
#[allow(dead_code)]
pub fn config(cases: u32) -> Config {
    let cases = std::env::var("METATOR_PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(cases);
    Config {
        cases,
        failure_persistence: Some(Box::new(FileFailurePersistence::Off)),
        max_shrink_iters: 4096,
        ..Config::default()
    }
}
