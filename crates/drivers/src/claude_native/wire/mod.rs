//! Claude Code's stream-json protocol: launch arguments, the messages we send, and the
//! translation of what it prints into hub events. Pure functions, so the protocol is tested
//! without a `claude` process.

mod control;
mod flavor;
mod limits;
mod tools;
mod translate_events;
mod translator;

pub use control::qoder_input_tokens;
pub(crate) use control::{
    args, control_answer, control_error, control_request, control_success, set_effort,
    user_content, user_message,
};
pub(crate) use flavor::{DEFAULT_SETTING_SOURCES, Flavor, Launch, Start};
pub use limits::usage_limits;
pub(crate) use limits::{
    commands, context_parts_for_window, permission_request, permission_response,
    qoder_usage_limits,
};
#[cfg(test)]
pub(crate) use limits::{context_parts, rate_limit_event};
#[cfg(test)]
pub(crate) use tools::{tool_call, tool_detail};
pub(crate) use translator::Translator;

#[cfg(test)]
mod tests;
