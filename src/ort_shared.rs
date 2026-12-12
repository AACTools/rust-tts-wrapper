//! One `ort` environment for the whole process.
//!
//! ort allows a single [`ort::environment::Environment`] per process;
//! a second `ort::init().build()` fails with "only one environment is
//! allowed per process". Each ort-backed feature (pocket, word-align,
//! byt5-p2g) used to build its own — fine alone, broken the moment a
//! consumer combines two engines in one app (caught by the Phonon
//! live test running the aligner and P2G in one process).
//!
//! Everything in this crate goes through [`env()`]; the first caller
//! initializes it, the rest share it.
//!
//! Limitation: the floravox dependency tree (`floravox-core`'s
//! `backends.rs`, `floravox-g2p`'s `byt5.rs`) builds its own ort
//! environments inside that crate, which we cannot route through this
//! one. A build combining `floravox` with another ort feature can
//! still hit the one-environment limit; that is pre-existing and
//! tracked upstream of this module.

use std::sync::OnceLock;

/// The process-wide ort environment, initialized on first use.
///
/// # Errors
/// When ort refuses to initialize (rare; the error is returned once
/// and cached).
pub(crate) fn env() -> Result<&'static ort::environment::Environment, String> {
    static ENV: OnceLock<Result<ort::environment::Environment, String>> = OnceLock::new();
    ENV.get_or_init(|| {
        ort::init()
            .build()
            .map_err(|e| format!("ort environment: {e}"))
    })
    .as_ref()
    .map_err(Clone::clone)
}
