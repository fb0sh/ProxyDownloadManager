//! Headless benchmark & throughput test harness for `pdm-core`.

pub use pdm_core::{
    config, engine, filename, headers, network, probe, retry, state, types, worker,
};

/// Local HTTP server used by reuse/throughput/adaptive tests.
pub mod testserver;

#[cfg(test)]
mod caplog;

#[cfg(test)]
mod perf_tests;

#[cfg(test)]
mod real_bench;
