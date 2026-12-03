//! How the unit enums of core are spelled in TEXT columns: the same words their serde form
//! uses, written down once per enum so storing and reading never goes through JSON.
//! Both directions come from one list, so a variant missing from it does not compile.

use crossagents_core::{
    AgentStatus, ClaimRole, CoreError, DeviceLevel, HumanItemStatus, NameSource, RunStatus,
    SessionDomain, TaskStatus,
};

use crate::storage;

pub(crate) trait SqlEnum: Copy {
    /// What the enum is called in error messages.
    const KIND: &'static str;

    fn sql_word(self) -> &'static str;

    fn from_sql_word(word: &str) -> Option<Self>;
}

macro_rules! sql_enum {
    ($ty:ident { $($variant:ident => $word:literal),+ $(,)? }) => {
        impl SqlEnum for $ty {
            const KIND: &'static str = stringify!($ty);

            fn sql_word(self) -> &'static str {
                match self {
                    $($ty::$variant => $word,)+
                }
            }

            fn from_sql_word(word: &str) -> Option<Self> {
                match word {
                    $($word => Some($ty::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

sql_enum!(SessionDomain {
    Solo => "solo",
    Team => "team",
});

sql_enum!(AgentStatus {
    Stopped => "stopped",
    Starting => "starting",
    Idle => "idle",
    Running => "running",
    Error => "error",
});

sql_enum!(NameSource {
    Chosen => "chosen",
    Generated => "generated",
});

sql_enum!(ClaimRole {
    Lead => "lead",
    Worker => "worker",
    Reviewer => "reviewer",
});

sql_enum!(HumanItemStatus {
    Open => "open",
    Answered => "answered",
    Defaulted => "defaulted",
    Dismissed => "dismissed",
});

sql_enum!(RunStatus {
    Planning => "planning",
    AwaitingApproval => "awaiting_approval",
    Running => "running",
    Paused => "paused",
    Completed => "completed",
    Failed => "failed",
    Cancelled => "cancelled",
});

sql_enum!(TaskStatus {
    Pending => "pending",
    Running => "running",
    WaitingAnswer => "waiting_answer",
    Verifying => "verifying",
    Retrying => "retrying",
    Escalated => "escalated",
    Reviewing => "reviewing",
    Passed => "passed",
    Merged => "merged",
    Failed => "failed",
    Cancelled => "cancelled",
    Stalled => "stalled",
});

sql_enum!(DeviceLevel {
    Read => "read",
    Write => "write",
    Admin => "admin",
});

/// Reads the word a column holds.
pub(crate) fn enum_from<T: SqlEnum>(word: &str) -> Result<T, CoreError> {
    T::from_sql_word(word).ok_or_else(|| storage(format!("unknown {} {word:?}", T::KIND)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words are the serde spelling, which is what rows written by older builds hold.
    fn agrees_with_serde<T>(all: &[T])
    where
        T: SqlEnum + serde::Serialize + std::fmt::Debug + PartialEq,
    {
        for &value in all {
            let json = serde_json::to_string(&value).unwrap();
            assert_eq!(json, format!("\"{}\"", value.sql_word()), "{value:?}");
            assert_eq!(T::from_sql_word(value.sql_word()), Some(value));
        }
        assert_eq!(T::from_sql_word("no-such-word"), None);
    }

    #[test]
    fn words_match_the_serde_form() {
        agrees_with_serde(&[
            AgentStatus::Stopped,
            AgentStatus::Starting,
            AgentStatus::Idle,
            AgentStatus::Running,
            AgentStatus::Error,
        ]);
        agrees_with_serde(&[NameSource::Chosen, NameSource::Generated]);
        agrees_with_serde(&[ClaimRole::Lead, ClaimRole::Worker, ClaimRole::Reviewer]);
        agrees_with_serde(&[
            HumanItemStatus::Open,
            HumanItemStatus::Answered,
            HumanItemStatus::Defaulted,
            HumanItemStatus::Dismissed,
        ]);
        agrees_with_serde(&[
            RunStatus::Planning,
            RunStatus::AwaitingApproval,
            RunStatus::Running,
            RunStatus::Paused,
            RunStatus::Completed,
            RunStatus::Failed,
            RunStatus::Cancelled,
        ]);
        agrees_with_serde(&TaskStatus::ALL);
        agrees_with_serde(&[DeviceLevel::Read, DeviceLevel::Write, DeviceLevel::Admin]);
    }
}
