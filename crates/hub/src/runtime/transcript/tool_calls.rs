use crossagents_api_types::{TranscriptItem, TranscriptTurn};
use crossagents_core::{ToolDetail, ToolStatus};

pub(super) fn find_tool_call_mut<'a>(
    turn: &'a mut TranscriptTurn,
    id: &str,
) -> Option<&'a mut TranscriptItem> {
    turn.items.iter_mut().find(|item| {
        matches!(item, TranscriptItem::ToolCall { tool_call_id, .. } if tool_call_id == id)
    })
}

/// Starts and updates describe the same call. A delayed nonterminal event must not
/// undo progress or replace an already reported result title.
pub(super) fn merge_tool_call(
    item: &mut TranscriptItem,
    new_title: Option<&str>,
    new_kind: Option<&str>,
    new_status: Option<ToolStatus>,
) {
    if let TranscriptItem::ToolCall { title, kind, status, detail, .. } = item {
        let stale = matches!(
            (*status, new_status),
            (ToolStatus::InProgress, Some(ToolStatus::Pending))
                | (ToolStatus::Completed | ToolStatus::Failed,
                    Some(ToolStatus::Pending | ToolStatus::InProgress))
        );
        if !stale {
            if let Some(new_title) = new_title
                && detail.as_ref().is_none_or(|d| d.command.is_none())
            {
                *title = new_title.to_owned();
            }
            if let Some(new_status) = new_status {
                *status = new_status;
            }
        }
        if let Some(new_kind) = new_kind {
            *kind = Some(new_kind.to_owned());
        }
    }
}

/// Detail events can carry different fields at different stages of a tool call.
pub(super) fn merge_tool_detail(detail: &mut ToolDetail, update: &ToolDetail) {
    macro_rules! update_field {
        ($($field:ident),+ $(,)?) => {$(
            if let Some(value) = &update.$field {
                detail.$field = Some(value.clone());
            }
        )+};
    }
    update_field!(command, cwd, output, arguments, result, error);
    detail.exit_code = update.exit_code.or(detail.exit_code);
    detail.duration_ms = update.duration_ms.or(detail.duration_ms);
    if !update.changes.is_empty() {
        detail.changes.clone_from(&update.changes);
    }
}
