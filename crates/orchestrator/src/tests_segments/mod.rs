//! A teammate is one person with one conversation: a
//! task does not start an execution session of the teammate, the teammate itself moves into
//! the task's worktree in a new CLI session — a segment of its own — and goes home when the
//! task ends. These go through the orchestrator with a host that records what it is asked
//! (moves, sends, clones) and a fake workspace.

mod tests_address;
mod tests_dispatch;
mod tests_helpers;
mod tests_overrides;
