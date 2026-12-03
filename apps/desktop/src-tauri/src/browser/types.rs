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

fn deserialize_rounded_i64<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct RoundedI64Visitor;

    impl serde::de::Visitor<'_> for RoundedI64Visitor {
        type Value = i64;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("an integer or finite float")
        }

        fn visit_i64<E>(self, value: i64) -> Result<i64, E> {
            Ok(value)
        }

        fn visit_u64<E>(self, value: u64) -> Result<i64, E> {
            Ok(i64::try_from(value).unwrap_or(i64::MAX))
        }

        fn visit_f64<E>(self, value: f64) -> Result<i64, E>
        where
            E: serde::de::Error,
        {
            if !value.is_finite() {
                return Err(E::custom("expected finite number"));
            }
            let rounded = value.round();
            if rounded <= i64::MIN as f64 {
                Ok(i64::MIN)
            } else if rounded >= 9_223_372_036_854_775_808.0_f64 {
                Ok(i64::MAX)
            } else {
                Ok(rounded as i64)
            }
        }
    }

    deserializer.deserialize_any(RoundedI64Visitor)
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
        #[serde(deserialize_with = "deserialize_rounded_i64")]
        scroll_y: i64,
        #[serde(deserialize_with = "deserialize_rounded_i64")]
        max_scroll_y: i64,
        at_top: bool,
        at_bottom: bool,
    },
    Ok {
        ok: bool,
    },
}
