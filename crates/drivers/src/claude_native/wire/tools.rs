use crossagents_core::{FileChange, ToolDetail};
use serde_json::{Value, json};

/// Tool results longer than this are cut (the end is kept for output, the start for results).
pub(super) const RESULT_LIMIT: usize = 16 * 1024;
/// How much base64 of a tool result's images is kept.
pub(super) const IMAGES_LIMIT: usize = 8 * 1024 * 1024;

/// `(title, kind)` of a tool call, in the hub's kinds (`execute`, `edit`, `read`, ...).
pub(crate) fn tool_call(name: &str, input: &Value) -> (String, &'static str) {
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default();
    let (title, kind) = match name {
        "Bash" | "PowerShell" => (
            text("command")
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned(),
            "execute",
        ),
        "Write" => (format!("Write {}", text("file_path")), "edit"),
        "Edit" | "MultiEdit" => (format!("Edit {}", text("file_path")), "edit"),
        "NotebookEdit" => (format!("Edit {}", text("notebook_path")), "edit"),
        "Read" => (format!("Read {}", text("file_path")), "read"),
        "Glob" => (format!("Find {}", text("pattern")), "search"),
        "Grep" => (format!("Search {}", text("pattern")), "search"),
        "WebSearch" => (format!("Web search {}", text("query")), "search"),
        "WebFetch" => (format!("Fetch {}", text("url")), "read"),
        "Task" | "Agent" => (text("description").to_owned(), "agent"),
        "TodoWrite" => ("Update the plan".to_owned(), "other"),
        _ => match name.strip_prefix("mcp__").and_then(|n| n.split_once("__")) {
            Some((server, tool)) => (format!("{server}.{tool}"), "mcp"),
            None => (name.to_owned(), "tool"),
        },
    };
    let title = title.trim();
    (if title.is_empty() { name } else { title }.to_owned(), kind)
}

/// What a finished tool call did. `result` is the message's structured `tool_use_result`,
/// `text` the result as the model saw it.
pub(crate) fn tool_detail(
    name: &str,
    input: &Value,
    result: Option<&Value>,
    text: &str,
    is_error: bool,
) -> ToolDetail {
    let (_, kind) = tool_call(name, input);
    let error = || is_error.then(|| text.to_owned());
    match kind {
        "execute" => {
            let mut detail = ToolDetail {
                command: input
                    .get("command")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                ..ToolDetail::default()
            };
            let streams: Vec<&str> = ["stdout", "stderr"]
                .into_iter()
                .filter_map(|k| result?.get(k)?.as_str())
                .filter(|s| !s.is_empty())
                .collect();
            detail.output = Some(tail(&if streams.is_empty() {
                text.to_owned()
            } else {
                streams.join("\n")
            }));
            detail.exit_code = if is_error {
                exit_code(text)
            } else {
                result.filter(|r| r.get("stdout").is_some()).map(|_| 0)
            };
            if is_error && detail.exit_code.is_none() {
                detail.error = Some(text.to_owned());
            }
            detail
        }
        "edit" => ToolDetail {
            changes: result
                .and_then(file_change)
                .or_else(|| (!is_error).then(|| input_change(name, input, text))?)
                .into_iter()
                .collect(),
            error: error(),
            ..ToolDetail::default()
        },
        // The file itself is not worth keeping, unless it is an image: its path lets a client
        // show what the agent looked at.
        "read" if name == "Read" => ToolDetail {
            arguments: input
                .get("file_path")
                .and_then(Value::as_str)
                .filter(|path| is_image_path(path))
                .map(|_| serde_json::to_string_pretty(input).unwrap_or_default()),
            error: error(),
            ..ToolDetail::default()
        },
        _ => ToolDetail {
            arguments: Some(serde_json::to_string_pretty(input).unwrap_or_default()),
            result: (!is_error).then(|| head(text)),
            error: error(),
            ..ToolDetail::default()
        },
    }
}

/// "Exit code 2" in a failed shell call's result.
fn exit_code(text: &str) -> Option<i32> {
    let rest = &text[text.find("Exit code ")? + "Exit code ".len()..];
    let digits: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    digits.parse().ok()
}

/// The file an Edit / Write changed, with a unified diff.
fn file_change(result: &Value) -> Option<FileChange> {
    let path = result.get("filePath")?.as_str()?.to_owned();
    let created = result.get("type").and_then(Value::as_str) == Some("create");
    let diff = if created {
        let content = result
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let lines: Vec<&str> = content.lines().collect();
        let mut diff = format!("@@ -0,0 +1,{} @@\n", lines.len());
        for line in lines {
            diff.push('+');
            diff.push_str(line);
            diff.push('\n');
        }
        diff
    } else {
        patch_diff(result.get("structuredPatch")?)
    };
    Some(FileChange {
        path,
        kind: if created { "add" } else { "update" }.to_owned(),
        diff,
    })
}

/// The change a Write / Edit / MultiEdit asked for, when no structured result says what it
/// did (CodeBuddy sends only the text). Hunks carry no line numbers, and a Write over an
/// existing file shows only the new content.
fn input_change(name: &str, input: &Value, text: &str) -> Option<FileChange> {
    let path = input.get("file_path")?.as_str()?.to_owned();
    let str_of = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
    let lines = |prefix: char, s: &str| -> String {
        s.lines().map(|line| format!("{prefix}{line}\n")).collect()
    };
    let (kind, diff) = match name {
        "Write" => {
            let content = str_of(input, "content")?;
            let created = text.to_ascii_lowercase().contains("created");
            let header = if created {
                format!("@@ -0,0 +1,{} @@\n", content.lines().count())
            } else {
                "@@ @@\n".to_owned()
            };
            (
                if created { "add" } else { "update" },
                header + &lines('+', &content),
            )
        }
        "Edit" | "MultiEdit" => {
            let edits = match input.get("edits").and_then(Value::as_array) {
                Some(edits) => edits.iter().collect(),
                None => vec![input],
            };
            let diff: String = edits
                .into_iter()
                .filter_map(|edit| {
                    let old = str_of(edit, "old_string")?;
                    let new = str_of(edit, "new_string")?;
                    Some(format!("@@ @@\n{}{}", lines('-', &old), lines('+', &new)))
                })
                .collect();
            if diff.is_empty() {
                return None;
            }
            ("update", diff)
        }
        _ => return None,
    };
    Some(FileChange {
        path,
        kind: kind.to_owned(),
        diff,
    })
}

/// Claude Code's `structuredPatch` hunks as unified diff text.
fn patch_diff(hunks: &Value) -> String {
    let mut diff = String::new();
    for hunk in hunks.as_array().into_iter().flatten() {
        let num = |key: &str| hunk.get(key).and_then(Value::as_u64).unwrap_or(0);
        diff.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            num("oldStart"),
            num("oldLines"),
            num("newStart"),
            num("newLines")
        ));
        for line in hunk
            .get("lines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            diff.push_str(line);
            diff.push('\n');
        }
    }
    diff
}

fn tail(text: &str) -> String {
    if text.len() <= RESULT_LIMIT {
        return text.to_owned();
    }
    let mut start = text.len() - RESULT_LIMIT;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &text[start..])
}

fn head(text: &str) -> String {
    if text.len() <= RESULT_LIMIT {
        return text.to_owned();
    }
    let mut end = RESULT_LIMIT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// A `tool_result` block's content: a string or text blocks.
pub(super) fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn is_image_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [
        ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".ico", ".avif",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

/// A `tool_result`'s images as MCP image blocks, the shape clients read out of `result`. They
/// are not cut like text, which would break them: what does not fit is left out.
pub(super) fn result_images(content: Option<&Value>) -> Vec<Value> {
    let mut room = IMAGES_LIMIT;
    content
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|b| b.get("type").and_then(Value::as_str) == Some("image"))
        .filter_map(|b| {
            let source = b.get("source")?;
            let data = source.get("data")?.as_str()?;
            let mime = source.get("media_type")?.as_str()?;
            room = room.checked_sub(data.len())?;
            Some(json!({ "type": "image", "data": data, "mimeType": mime }))
        })
        .collect()
}
