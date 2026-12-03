//! The edges of the verification gate: what happens when the checks
//! themselves cannot run, when the hub restarts in the middle of one, when a run is cancelled
//! under one, and what an agent that cannot be let go of keeps.
//!
//! These go through the orchestrator directly, with a fake host and a fake workspace: the
//! failure they need (a commit that cannot be made, an agent that will not go home) is not
//! something a real git or a real hub can be made to do on demand.

mod tests_checks;
mod tests_cleanup;
mod tests_finish;
mod tests_helpers;
mod tests_review;
