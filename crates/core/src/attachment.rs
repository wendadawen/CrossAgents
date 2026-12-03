//! Files that come with a message: stored by the hub, handed to
//! drivers as paths and described in events; never their bytes in the store.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Bytes of one text attachment a driver puts in the prompt itself; longer ones are named
/// by path instead.
pub(crate) const INLINE_TEXT_LIMIT: u64 = 256 * 1024;

/// A kind of file, as drivers and clients treat them: images go as image blocks to drivers that
/// take them, PDFs as document blocks or path references, small text inline in the prompt, and
/// audio/video/documents by path reference so agents can read or process them with tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Image,
    Pdf,
    /// Text and JSON: small ones are inlined, longer ones named by path.
    Text,
    Audio,
    Video,
    /// Office documents, archives, and other allowed binary files passed by path.
    File,
}

struct MimeSpec {
    mime: &'static str,
    kind: AttachmentKind,
    /// Fixed extension from the MIME type, or `None` when the file name's suffix is kept
    /// (falling back to `"txt"`).
    ext: Option<&'static str>,
}

const MIME_SPECS: &[MimeSpec] = &[
    MimeSpec { mime: "image/png", kind: AttachmentKind::Image, ext: Some("png") },
    MimeSpec { mime: "image/jpeg", kind: AttachmentKind::Image, ext: Some("jpg") },
    MimeSpec { mime: "image/gif", kind: AttachmentKind::Image, ext: Some("gif") },
    MimeSpec { mime: "image/webp", kind: AttachmentKind::Image, ext: Some("webp") },
    MimeSpec { mime: "image/bmp", kind: AttachmentKind::Image, ext: Some("bmp") },
    MimeSpec { mime: "image/svg+xml", kind: AttachmentKind::Image, ext: Some("svg") },
    MimeSpec { mime: "application/pdf", kind: AttachmentKind::Pdf, ext: Some("pdf") },
    MimeSpec { mime: "application/json", kind: AttachmentKind::Text, ext: Some("json") },
    MimeSpec { mime: "application/ld+json", kind: AttachmentKind::Text, ext: Some("json") },
    MimeSpec { mime: "application/xml", kind: AttachmentKind::Text, ext: None },
    MimeSpec { mime: "application/javascript", kind: AttachmentKind::Text, ext: None },
    MimeSpec { mime: "application/x-javascript", kind: AttachmentKind::Text, ext: None },
    MimeSpec { mime: "application/typescript", kind: AttachmentKind::Text, ext: None },
    MimeSpec { mime: "application/yaml", kind: AttachmentKind::Text, ext: None },
    MimeSpec { mime: "application/x-yaml", kind: AttachmentKind::Text, ext: None },
    MimeSpec { mime: "application/toml", kind: AttachmentKind::Text, ext: None },
    MimeSpec { mime: "application/sql", kind: AttachmentKind::Text, ext: None },
    MimeSpec { mime: "application/x-sh", kind: AttachmentKind::Text, ext: None },
    MimeSpec { mime: "application/rtf", kind: AttachmentKind::Text, ext: Some("rtf") },
    MimeSpec { mime: "audio/mpeg", kind: AttachmentKind::Audio, ext: Some("mp3") },
    MimeSpec { mime: "audio/mp3", kind: AttachmentKind::Audio, ext: Some("mp3") },
    MimeSpec { mime: "audio/wav", kind: AttachmentKind::Audio, ext: Some("wav") },
    MimeSpec { mime: "audio/x-wav", kind: AttachmentKind::Audio, ext: Some("wav") },
    MimeSpec { mime: "audio/wave", kind: AttachmentKind::Audio, ext: Some("wav") },
    MimeSpec { mime: "audio/mp4", kind: AttachmentKind::Audio, ext: Some("m4a") },
    MimeSpec { mime: "audio/x-m4a", kind: AttachmentKind::Audio, ext: Some("m4a") },
    MimeSpec { mime: "audio/m4a", kind: AttachmentKind::Audio, ext: Some("m4a") },
    MimeSpec { mime: "audio/ogg", kind: AttachmentKind::Audio, ext: Some("ogg") },
    MimeSpec { mime: "audio/opus", kind: AttachmentKind::Audio, ext: Some("opus") },
    MimeSpec { mime: "audio/webm", kind: AttachmentKind::Audio, ext: Some("weba") },
    MimeSpec { mime: "audio/flac", kind: AttachmentKind::Audio, ext: Some("flac") },
    MimeSpec { mime: "audio/x-flac", kind: AttachmentKind::Audio, ext: Some("flac") },
    MimeSpec { mime: "audio/aac", kind: AttachmentKind::Audio, ext: Some("aac") },
    MimeSpec { mime: "video/mp4", kind: AttachmentKind::Video, ext: Some("mp4") },
    MimeSpec { mime: "video/webm", kind: AttachmentKind::Video, ext: Some("webm") },
    MimeSpec { mime: "video/quicktime", kind: AttachmentKind::Video, ext: Some("mov") },
    MimeSpec { mime: "video/x-m4v", kind: AttachmentKind::Video, ext: Some("m4v") },
    MimeSpec { mime: "video/ogg", kind: AttachmentKind::Video, ext: Some("ogv") },
    MimeSpec { mime: "video/x-matroska", kind: AttachmentKind::Video, ext: Some("mkv") },
    MimeSpec { mime: "application/zip", kind: AttachmentKind::File, ext: Some("zip") },
    MimeSpec { mime: "application/x-zip-compressed", kind: AttachmentKind::File, ext: Some("zip") },
    MimeSpec { mime: "application/gzip", kind: AttachmentKind::File, ext: Some("gz") },
    MimeSpec { mime: "application/x-gzip", kind: AttachmentKind::File, ext: Some("gz") },
    MimeSpec { mime: "application/x-tar", kind: AttachmentKind::File, ext: Some("tar") },
    MimeSpec { mime: "application/msword", kind: AttachmentKind::File, ext: Some("doc") },
    MimeSpec {
        mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        kind: AttachmentKind::File,
        ext: Some("docx"),
    },
    MimeSpec { mime: "application/vnd.ms-excel", kind: AttachmentKind::File, ext: Some("xls") },
    MimeSpec {
        mime: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        kind: AttachmentKind::File,
        ext: Some("xlsx"),
    },
    MimeSpec { mime: "application/vnd.ms-powerpoint", kind: AttachmentKind::File, ext: Some("ppt") },
    MimeSpec {
        mime: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        kind: AttachmentKind::File,
        ext: Some("pptx"),
    },
    MimeSpec { mime: "application/epub+zip", kind: AttachmentKind::File, ext: Some("epub") },
];

fn normalize_mime(mime: &str) -> String {
    mime.split(';')
        .next()
        .unwrap_or(mime)
        .trim()
        .to_ascii_lowercase()
}

fn lookup_mime(bare_lower: &str) -> Option<&'static MimeSpec> {
    MIME_SPECS.iter().find(|spec| spec.mime == bare_lower)
}

impl AttachmentKind {
    /// The kind of an allowed `mime` (`api_types::attachment_mime_ok`); `None` for others.
    pub fn of_mime(mime: &str) -> Option<Self> {
        let bare = normalize_mime(mime);
        if let Some(spec) = lookup_mime(&bare) {
            return Some(spec.kind);
        }
        bare.starts_with("text/").then_some(Self::Text)
    }

    /// How a person names it in a message ("image", "PDF", "text", "audio", "video", "file").
    pub fn noun(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Pdf => "PDF",
            Self::Text => "text",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::File => "file",
        }
    }
}

/// Canonical MIME type and [`AttachmentKind`] for a supported file extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileTypeSpec {
    pub mime: &'static str,
    pub kind: AttachmentKind,
}

/// Resolves a file extension (case-insensitive, with or without leading `.`) to its canonical
/// MIME type and [`AttachmentKind`].
pub fn type_for_ext(ext: &str) -> Option<FileTypeSpec> {
    let ext = ext.strip_prefix('.').unwrap_or(ext).to_ascii_lowercase();
    let (mime, kind) = match ext.as_str() {
        "png" => ("image/png", AttachmentKind::Image),
        "jpg" | "jpeg" => ("image/jpeg", AttachmentKind::Image),
        "gif" => ("image/gif", AttachmentKind::Image),
        "webp" => ("image/webp", AttachmentKind::Image),
        "bmp" => ("image/bmp", AttachmentKind::Image),
        "svg" => ("image/svg+xml", AttachmentKind::Image),
        "mp3" => ("audio/mpeg", AttachmentKind::Audio),
        "wav" => ("audio/wav", AttachmentKind::Audio),
        "m4a" => ("audio/mp4", AttachmentKind::Audio),
        "ogg" | "oga" => ("audio/ogg", AttachmentKind::Audio),
        "opus" => ("audio/opus", AttachmentKind::Audio),
        "weba" => ("audio/webm", AttachmentKind::Audio),
        "flac" => ("audio/flac", AttachmentKind::Audio),
        "aac" => ("audio/aac", AttachmentKind::Audio),
        "mp4" => ("video/mp4", AttachmentKind::Video),
        "webm" => ("video/webm", AttachmentKind::Video),
        "mov" => ("video/quicktime", AttachmentKind::Video),
        "m4v" => ("video/x-m4v", AttachmentKind::Video),
        "ogv" => ("video/ogg", AttachmentKind::Video),
        "mkv" => ("video/x-matroska", AttachmentKind::Video),
        "pdf" => ("application/pdf", AttachmentKind::Pdf),
        "txt" | "log" | "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go"
        | "java" | "c" | "h" | "cpp" | "cc" | "hpp" | "toml" | "yaml" | "yml" | "sh"
        | "ps1" | "sql" | "ini" | "cfg" | "env" => ("text/plain", AttachmentKind::Text),
        "md" | "markdown" => ("text/markdown", AttachmentKind::Text),
        "json" => ("application/json", AttachmentKind::Text),
        "csv" => ("text/csv", AttachmentKind::Text),
        "xml" => ("application/xml", AttachmentKind::Text),
        "html" | "htm" => ("text/html", AttachmentKind::Text),
        "css" => ("text/css", AttachmentKind::Text),
        "rtf" => ("application/rtf", AttachmentKind::Text),
        "zip" => ("application/zip", AttachmentKind::File),
        "gz" => ("application/gzip", AttachmentKind::File),
        "tar" => ("application/x-tar", AttachmentKind::File),
        "doc" => ("application/msword", AttachmentKind::File),
        "docx" => (
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            AttachmentKind::File,
        ),
        "xls" => ("application/vnd.ms-excel", AttachmentKind::File),
        "xlsx" => (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            AttachmentKind::File,
        ),
        "ppt" => ("application/vnd.ms-powerpoint", AttachmentKind::File),
        "pptx" => (
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            AttachmentKind::File,
        ),
        "epub" => ("application/epub+zip", AttachmentKind::File),
        _ => return None,
    };
    Some(FileTypeSpec { mime, kind })
}

/// Resolves `path`'s extension to its canonical MIME type and [`AttachmentKind`].
pub fn type_for_path(path: &Path) -> Option<FileTypeSpec> {
    let ext = path.extension()?.to_str()?;
    type_for_ext(ext)
}

/// The extension a stored file is kept under, from its type: images, audio, video, PDF and JSON
/// by their `mime`, text and generic files by the suffix their name carries (`txt`/`bin` when
/// missing). Only the extension is taken from the name, never the name itself, so nothing a
/// person calls a file can decide where it is written.
///
/// It matters because some CLIs (with-cli, Codex) open a file handed to them by its
/// extension and drop one that has none: `unsupported image format: , only PNG/JPG/...`.
pub fn ext_for<'a>(mime: &str, name: &'a str) -> &'a str {
    let safe_name_ext = || {
        name.rsplit_once('.')
            .map(|(_, ext)| ext)
            .filter(|ext| {
                !ext.is_empty() && ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric())
            })
    };
    let bare = normalize_mime(mime);
    if let Some(spec) = lookup_mime(&bare) {
        return match spec.ext {
            Some(ext) => ext,
            None => safe_name_ext().unwrap_or("txt"),
        };
    }
    if bare.starts_with("text/") {
        return safe_name_ext().unwrap_or("txt");
    }
    // Not offered for messages; named all the same rather than left bare.
    "bin"
}

/// Which kinds of file an agent takes. Other kinds are refused rather
/// than passed as a reference the agent cannot use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AttachmentSupport {
    pub image: bool,
    pub pdf: bool,
    pub text: bool,
}

impl AttachmentSupport {
    pub const ALL: Self = Self {
        image: true,
        pdf: true,
        text: true,
    };
    /// Every driver can put text in the prompt; not all take images or documents.
    pub const TEXT_ONLY: Self = Self {
        image: false,
        pdf: false,
        text: true,
    };

    pub fn allows(self, kind: AttachmentKind) -> bool {
        match kind {
            AttachmentKind::Image => self.image,
            AttachmentKind::Pdf => self.pdf,
            // Audio, video and general files are handed as local file references when the driver
            // accepts text prompts, so agents can inspect, transcribe or process them via tools.
            AttachmentKind::Text
            | AttachmentKind::Audio
            | AttachmentKind::Video
            | AttachmentKind::File => self.text,
        }
    }

    /// The kinds it takes, in the order messages name them.
    pub fn kinds(self) -> Vec<AttachmentKind> {
        [
            (self.image, AttachmentKind::Image),
            (self.pdf, AttachmentKind::Pdf),
            (self.text, AttachmentKind::Text),
        ]
        .into_iter()
        .filter_map(|(takes, kind)| takes.then_some(kind))
        .collect()
    }
}

impl Default for AttachmentSupport {
    fn default() -> Self {
        Self::TEXT_ONLY
    }
}

/// A file sent with a message, as kept on disk by the hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Attachment {
    /// The content's sha256, lowercase hex.
    pub id: String,
    pub name: String,
    pub mime: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub size: u64,
    /// Where the hub keeps it.
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub path: PathBuf,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        self.kind() == Some(AttachmentKind::Image)
    }

    pub fn is_pdf(&self) -> bool {
        self.kind() == Some(AttachmentKind::Pdf)
    }

    /// Text a driver can put in the prompt as it is.
    pub fn is_text(&self) -> bool {
        self.kind() == Some(AttachmentKind::Text)
    }

    /// The kind drivers think in.
    pub fn kind(&self) -> Option<AttachmentKind> {
        AttachmentKind::of_mime(&self.mime)
    }

    /// The file's contents as text, when it is text and small enough to inline.
    pub fn inline_text(&self) -> Option<String> {
        if !self.is_text() || self.size > INLINE_TEXT_LIMIT {
            return None;
        }
        let bytes = std::fs::read(&self.path).ok()?;
        String::from_utf8(bytes).ok()
    }

    /// One line naming the file for an agent that reads it itself.
    pub fn reference(&self) -> String {
        format!(
            "[attached file: {} ({}, {} bytes) at {}]",
            self.name,
            self.mime,
            self.size,
            self.path.display()
        )
    }

    /// The text wrapped as one file for the prompt.
    pub fn as_file_block(&self, text: &str) -> String {
        format!("<file name=\"{}\">\n{text}\n</file>", self.name)
    }
}

/// What one turn is asked: the message and its files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub attachments: Vec<Attachment>,
}

impl Prompt {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            attachments: Vec::new(),
        }
    }

    /// The message with every attachment written in: small text files inline, the others
    /// as references to their paths. For drivers that take text only.
    pub(crate) fn with_references(&self) -> String {
        let mut out = self.text.clone();
        for a in &self.attachments {
            out.push_str("\n\n");
            match a.inline_text() {
                Some(text) => out.push_str(&a.as_file_block(&text)),
                None => out.push_str(&a.reference()),
            }
        }
        out
    }
}

/// Whether `path` is a file under `dir` (after resolving `..` and links).
pub fn is_within(dir: &Path, path: &Path) -> bool {
    match (dir.canonicalize(), path.canonicalize()) {
        (Ok(dir), Ok(path)) => path.starts_with(dir),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &Path, name: &str, mime: &str, body: &[u8]) -> Attachment {
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        Attachment {
            id: "x".into(),
            name: name.into(),
            mime: mime.into(),
            size: body.len() as u64,
            path,
        }
    }

    #[test]
    fn text_files_go_inline_and_others_by_path() {
        let dir = std::env::temp_dir().join(format!("ca-attach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let prompt = Prompt {
            text: "look".into(),
            attachments: vec![
                file(&dir, "notes.md", "text/markdown", b"# hi"),
                file(&dir, "shot.png", "image/png", b"\x89PNG"),
            ],
        };
        let text = prompt.with_references();
        assert!(
            text.starts_with("look\n\n<file name=\"notes.md\">\n# hi\n</file>"),
            "{text}"
        );
        assert!(
            text.contains("[attached file: shot.png (image/png, 4 bytes) at "),
            "{text}"
        );
        assert!(prompt.attachments[1].is_image());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A stored file is named from its type: from the `mime` for images and documents, from
    /// the name's suffix for text, and only ever an extension, never the name itself.
    #[test]
    fn a_stored_file_gets_a_safe_extension() {
        assert_eq!(ext_for("image/png", "shot"), "png");
        assert_eq!(ext_for("image/jpeg", "x.png"), "jpg");
        assert_eq!(ext_for("image/gif", "x"), "gif");
        assert_eq!(ext_for("image/webp", "x"), "webp");
        assert_eq!(ext_for("application/pdf", "notes"), "pdf");
        assert_eq!(ext_for("application/json", "x"), "json");
        assert_eq!(ext_for("text/markdown", "notes.md"), "md");
        assert_eq!(ext_for("text/plain", "plain"), "txt");
        assert_eq!(ext_for("text/plain", "notes.txt"), "txt");
        // A name cannot decide where the file goes, nor what its extension looks like.
        assert_eq!(ext_for("text/plain", "../../etc/passwd"), "txt");
        assert_eq!(ext_for("text/plain", "trailing."), "txt");
        assert_eq!(ext_for("text/plain", "a.b c"), "txt");
        assert_eq!(ext_for("application/x-msdownload", "a.exe"), "bin");
        assert_eq!(ext_for("IMAGE/PNG", "shot"), "png");
        assert_eq!(ext_for("Image/Jpeg; charset=utf-8", "x"), "jpg");
        assert_eq!(ext_for("TEXT/MARKDOWN", "notes.md"), "md");
        assert_eq!(ext_for("APPLICATION/YAML", "cfg.yml"), "yml");
        assert_eq!(ext_for("APPLICATION/RTF", "doc"), "rtf");
    }

    #[test]
    fn kinds_and_what_an_agent_takes() {
        assert_eq!(
            AttachmentKind::of_mime("image/webp"),
            Some(AttachmentKind::Image)
        );
        assert_eq!(
            AttachmentKind::of_mime("application/pdf"),
            Some(AttachmentKind::Pdf)
        );
        assert_eq!(
            AttachmentKind::of_mime("text/markdown"),
            Some(AttachmentKind::Text)
        );
        assert_eq!(
            AttachmentKind::of_mime("application/json"),
            Some(AttachmentKind::Text)
        );
        assert_eq!(
            AttachmentKind::of_mime("audio/mpeg"),
            Some(AttachmentKind::Audio)
        );
        assert_eq!(
            AttachmentKind::of_mime("video/mp4"),
            Some(AttachmentKind::Video)
        );
        assert_eq!(
            AttachmentKind::of_mime("application/zip"),
            Some(AttachmentKind::File)
        );
        assert_eq!(
            AttachmentKind::of_mime("image/bmp"),
            Some(AttachmentKind::Image)
        );
        assert_eq!(AttachmentKind::of_mime("application/x-msdownload"), None);

        assert!(AttachmentSupport::ALL.allows(AttachmentKind::Pdf));
        assert!(AttachmentSupport::TEXT_ONLY.allows(AttachmentKind::Audio));
        assert!(AttachmentSupport::TEXT_ONLY.allows(AttachmentKind::Video));
        assert!(AttachmentSupport::TEXT_ONLY.allows(AttachmentKind::File));
        assert!(!AttachmentSupport::TEXT_ONLY.allows(AttachmentKind::Image));
        assert!(AttachmentSupport::TEXT_ONLY.allows(AttachmentKind::Text));
        assert_eq!(
            AttachmentSupport::TEXT_ONLY.kinds(),
            vec![AttachmentKind::Text]
        );
        assert_eq!(
            AttachmentSupport::ALL.kinds(),
            vec![
                AttachmentKind::Image,
                AttachmentKind::Pdf,
                AttachmentKind::Text
            ]
        );
    }

    #[test]
    fn canonical_extension_table_covers_all_media_and_document_types() {
        for (ext, mime, kind) in [
            ("PNG", "image/png", AttachmentKind::Image),
            ("jpeg", "image/jpeg", AttachmentKind::Image),
            ("bmp", "image/bmp", AttachmentKind::Image),
            ("svg", "image/svg+xml", AttachmentKind::Image),
            ("mp3", "audio/mpeg", AttachmentKind::Audio),
            ("oga", "audio/ogg", AttachmentKind::Audio),
            ("weba", "audio/webm", AttachmentKind::Audio),
            ("mp4", "video/mp4", AttachmentKind::Video),
            ("mkv", "video/x-matroska", AttachmentKind::Video),
            ("pdf", "application/pdf", AttachmentKind::Pdf),
            ("xml", "application/xml", AttachmentKind::Text),
            ("markdown", "text/markdown", AttachmentKind::Text),
            ("cc", "text/plain", AttachmentKind::Text),
            ("env", "text/plain", AttachmentKind::Text),
            ("rtf", "application/rtf", AttachmentKind::Text),
            (
                "docx",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                AttachmentKind::File,
            ),
            ("epub", "application/epub+zip", AttachmentKind::File),
        ] {
            let spec = type_for_ext(ext).expect(ext);
            assert_eq!(spec, FileTypeSpec { mime, kind }, "{ext}");
            assert_eq!(AttachmentKind::of_mime(spec.mime), Some(spec.kind), "{ext}");
            assert_eq!(
                type_for_path(Path::new(&format!("sample.{ext}"))),
                Some(spec),
                "{ext}"
            );
        }
        assert!(type_for_ext("exe").is_none());
        assert!(type_for_path(Path::new("README")).is_none());
    }
}
