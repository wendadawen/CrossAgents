use crossagents_core::{Attachment, Prompt};
use serde_json::json;

use super::super::*;

fn attach(dir: &std::path::Path, name: &str, mime: &str, body: &[u8]) -> Attachment {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    Attachment {
        id: "h".into(),
        name: name.into(),
        mime: mime.into(),
        size: body.len() as u64,
        path,
    }
}

#[tokio::test]
async fn files_become_content_blocks() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(user_content(&Prompt::text("hi")).await, json!("hi"));
    let prompt = Prompt {
        text: "see".into(),
        attachments: vec![
            attach(dir.path(), "a.png", "image/png", b"img"),
            attach(dir.path(), "b.pdf", "application/pdf", b"%PDF"),
            attach(dir.path(), "c.txt", "text/plain", b"note"),
        ],
    };
    let blocks = user_content(&prompt).await;
    assert_eq!(blocks[0], json!({ "type": "text", "text": "see" }));
    assert_eq!(blocks[1]["type"], "image");
    assert_eq!(
        blocks[1]["source"],
        json!({ "type": "base64", "media_type": "image/png", "data": "aW1n" })
    );
    assert_eq!(blocks[2]["type"], "document");
    assert_eq!(blocks[3]["text"], "<file name=\"c.txt\">\nnote\n</file>");
}
