//! Shared settings for the property tests. Compiled into both the library
//! and the app's tests.

use proptest::test_runner::{Config, RngSeed};

/// `cases` runs, or `PROPTEST_CASES` for a deeper run. Prints the seed so a
/// failure replays with `PROPTEST_RNG_SEED=<seed>`.
pub fn config(cases: u32) -> Config {
    let mut config = Config::default();
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = cases;
    }
    let seed = match config.rng_seed {
        RngSeed::Fixed(seed) => seed,
        RngSeed::Random => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos() as u64),
    };
    eprintln!("PROPTEST_RNG_SEED={seed}");
    config.rng_seed = RngSeed::Fixed(seed);
    config.failure_persistence = None;
    config
}
