//! Plugin lifecycle: installed CLIs, model choices, self-checks, version gates, shims, and run history.

pub(crate) mod cli_runs;
pub(crate) mod error_classify;
pub(crate) mod install;
pub(crate) mod models;
pub(crate) mod refresh;
pub(crate) mod self_check;
pub(crate) mod shims;
pub(crate) mod version_gate;
