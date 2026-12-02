use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub struct Bounds {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Action {
    Snapshot {
        #[serde(default)]
        selector: Option<String>,
        #[serde(default)]
        max_chars: Option<u32>,
    },
    Console,
    Click {
        reference: u32,
    },
    Type {
        reference: u32,
        text: String,
        submit: bool,
        #[serde(default = "default_true")]
        clear: bool,
    },
    Select {
        reference: u32,
        value: String,
    },
    Press {
        key: String,
    },
    Scroll {
        dy: f64,
        #[serde(default)]
        reference: Option<u32>,
    },
    Probe {
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        text_gone: Option<String>,
        #[serde(default)]
        selector: Option<String>,
        #[serde(default)]
        url: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct OkReply {
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScreenshotReply {
    pub base64: String,
    pub mime: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct BrowserConsoleEntry {
    pub level: String,
    pub text: String,
    pub ts: f64,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum BrowserActionResult {
    Console(Vec<BrowserConsoleEntry>),
    Snapshot {
        title: String,
        url: String,
        text: String,
    },
    Probe {
        matched: bool,
        url: String,
        title: String,
        #[serde(rename = "readyState", default, skip_serializing_if = "Option::is_none")]
        ready_state: Option<String>,
    },
    Select {
        ok: bool,
        selected_value: String,
        selected_label: String,
    },
    Scroll {
        ok: bool,
        scroll_y: i64,
        max_scroll_y: i64,
        at_top: bool,
        at_bottom: bool,
    },
    Ok {
        ok: bool,
    },
}
