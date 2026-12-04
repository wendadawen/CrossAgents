use crossagents_api_types::{TranscriptItem, TranscriptTurn};
use crossagents_core::ToolDetail;
use crossagents_core::tool_lifecycle::{LifecycleRecord, MergeResult, ToolCallKey, ToolLifecycle};

pub(super) fn find_tool_call_mut<'a>(
    turn: &'a mut TranscriptTurn,
    key: &ToolCallKey,
) -> Option<&'a mut TranscriptItem> {
    turn.items.iter_mut().find(|item| {
        matches!(item,
        TranscriptItem::ToolCall { key: Some(existing), .. } if existing == key)
    })
}

pub(super) fn merge_tool_call(
    item: &mut TranscriptItem,
    key: &ToolCallKey,
    new_title: Option<&str>,
    new_kind: Option<&str>,
    observed: Option<ToolLifecycle>,
) {
    if let TranscriptItem::ToolCall {
        title,
        kind,
        lifecycle,
        detail,
        ..
    } = item
    {
        if let Some(observed) = observed {
            let mut record = LifecycleRecord::new(key.clone(), *lifecycle);
            if matches!(
                record.observe(key, observed),
                MergeResult::Stale | MergeResult::Conflict
            ) {
                return;
            }
            *lifecycle = *record.lifecycle();
        }
        if let Some(new_title) = new_title
            && detail.as_ref().is_none_or(|d| d.command.is_none())
        {
            *title = new_title.to_owned();
        }
        if let Some(new_kind) = new_kind {
            *kind = Some(new_kind.to_owned());
        }
    }
}

pub(super) fn append_tool_output(item: &mut TranscriptItem, text: &str) {
    if let TranscriptItem::ToolCall { output, detail, .. } = item {
        output.get_or_insert_with(String::new).push_str(text);
        if let Some(detail) = detail
            && let Some(snapshot) = detail.output.as_mut()
        {
            snapshot.push_str(text);
        }
    }
}

/// The output field is cumulative whenever the driver provides a snapshot. A later
/// delta adds only the new bytes; retaining an earlier prefix would duplicate them.
pub(super) fn merge_tool_detail(item: &mut TranscriptItem, update: &ToolDetail) {
    let TranscriptItem::ToolCall {
        title,
        output,
        detail,
        ..
    } = item
    else {
        return;
    };
    if let Some(command) = &update.command {
        title.clone_from(command);
    }
    if let Some(snapshot) = &update.output {
        *output = Some(snapshot.clone());
    }
    let detail = detail.get_or_insert_with(Default::default);
    macro_rules! update_field {
        ($($field:ident),+ $(,)?) => {$(
            if let Some(value) = &update.$field { detail.$field = Some(value.clone()); }
        )+};
    }
    update_field!(command, cwd, output, arguments, result, error);
    detail.exit_code = update.exit_code.or(detail.exit_code);
    detail.duration_ms = update.duration_ms.or(detail.duration_ms);
    if !update.changes.is_empty() {
        detail.changes.clone_from(&update.changes);
    }
}
