//! Shared error keyword classification for CLI protocol witnesses and account self-checks.

const AUTH_WORDS: &[&str] = &[
    "not logged in",
    "please log in",
    "please set an auth",
    "authentication",
    "unauthorized",
    "invalid api key",
    "api key",
    "api_key",
    "credential",
    "sign in",
    "sign-in",
    "/login",
    "401",
    "403",
    "login",
];

const QUOTA_WORDS: &[&str] = &[
    "429",
    "rate limit",
    "rate_limit",
    "quota",
    "usage limit",
    "credit balance",
    "billing",
    "insufficient",
];

const NET_WORDS: &[&str] = &[
    "network",
    "timed out",
    "timeout",
    "超时",
    "connection",
    "dns",
    "econn",
    "proxy",
    "certificate",
    "tls",
    "502",
    "503",
    "overloaded",
];

// Broader stems and control/model stops that indicate vendor or user cancellation rather than
// a CLI protocol break (e.g. "auth" / "credit" / "model" / "killed" / "cancel").
const NON_PROTOCOL_EXTRA_WORDS: &[&str] = &["auth", "credit", "model", "killed", "cancel"];

const PROTOCOL_WORDS: &[&str] = &[
    "before the turn ended",
    "unknown flag",
    "unknown option",
    "unrecognized option",
    "unrecognized argument",
    "unexpected argument",
    "unknown argument",
    "invalid option",
    "cannot parse",
    "could not parse",
    "failed to parse",
    "parse error",
    "unexpected token",
    "crashed",
];

const OUTPUT_ERRORS: &[&str] = &[
    "not logged in",
    "please log in",
    "please run /login",
    "please set an auth",
    "authentication required",
    "invalid api key",
    "credit balance is too low",
    "exceeded your current quota",
    "you have hit your usage limit",
];

fn contains_any(lower: &str, words: &[&str]) -> bool {
    words.iter().any(|word| lower.contains(word))
}

/// Whether a session's error or exit message says the CLI could not be talked to, rather
/// than that the vendor refused the work (quota, rate limit, network, model). Only judged
/// for sessions in which the driver never parsed an event of the CLI's own.
pub(crate) fn protocol_failure(message: &str) -> bool {
    let lower = message.to_lowercase();
    if [AUTH_WORDS, QUOTA_WORDS, NET_WORDS, NON_PROTOCOL_EXTRA_WORDS]
        .into_iter()
        .any(|words| contains_any(&lower, words))
    {
        return false;
    }
    contains_any(&lower, PROTOCOL_WORDS)
}

pub(crate) fn classify_self_check_error(message: &str) -> &'static str {
    let lower = message.to_lowercase();
    if lower.contains("直连保护") || lower.contains("国内 ip") || lower.contains("国内ip") {
        return "network_error";
    }
    if contains_any(&lower, AUTH_WORDS) {
        return "auth_required";
    }
    if contains_any(&lower, QUOTA_WORDS) {
        return "quota_error";
    }
    if contains_any(&lower, NET_WORDS) {
        return "network_error";
    }
    if protocol_failure(message) {
        return "protocol_failed";
    }
    "failed"
}

pub(crate) fn output_error_reason(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    contains_any(&lower, OUTPUT_ERRORS).then_some(trimmed)
}
