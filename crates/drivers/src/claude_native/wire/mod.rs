//! Claude Code's stream-json protocol: launch arguments, the messages we send, and the
//! translation of what it prints into hub events. Pure functions, so the protocol is tested
//! without a `claude` process.

mod control;
mod flavor;
mod limits;
mod tools;
mod translate_events;
mod translator;

pub use control::{
    args, control_answer, control_error, control_request, control_success, qoder_input_tokens,
    set_effort, user_content, user_message,
};
pub use flavor::{DEFAULT_SETTING_SOURCES, Flavor, Launch, Start};
pub use limits::{
    commands, context_parts, context_parts_for_window, permission_request, permission_response,
    qoder_subscription_until, qoder_usage_limits, rate_limit_event, usage_limits,
};
pub use tools::{tool_call, tool_detail};
pub use translator::Translator;

#[cfg(test)]
mod tests;
