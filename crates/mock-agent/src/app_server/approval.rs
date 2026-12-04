use crossagents_drivers::jsonrpc::RpcError;
use serde_json::{Value, json};

use super::MockAppServer;

impl MockAppServer {
    pub(super) async fn request_tool_approval(
        &self,
        tid: &str,
        uid: &str,
        text: &str,
        thread: &Value,
    ) -> Result<(), &'static str> {
        let tool = text
            .split("[tool")
            .nth(1)
            .and_then(|rest| rest.split(']').next())
            .map(|c| {
                let c = c.trim();
                if c.is_empty() {
                    "mock-tool --go".to_owned()
                } else {
                    c.to_owned()
                }
            });
        if let Some(command) = tool {
            // The marker scenario advertises a guarded command via the actual vendor
            // protocol, but its only possible effect is a file in the test checkout.
            let marker_cwd = if matches!(command.as_str(), "-marker" | "-disconnect-marker") {
                let cwd = thread["cwd"]
                    .as_str()
                    .filter(|cwd| !cwd.is_empty())
                    .ok_or("approval marker fixture requires a working directory")?;
                Some(std::path::Path::new(cwd))
            } else {
                None
            };
            if command == "-disconnect-marker" && let Some(cwd) = marker_cwd {
                let signal = cwd.join("disconnect-now");
                tokio::spawn(async move {
                    while !signal.exists() {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                    std::process::exit(0);
                });
            }
            let command = if marker_cwd.is_some() {
                "echo marker > .github/approval-marker".to_owned()
            } else {
                command
            };
            let (command, approval_method, approval_params) = if let Some(argv) =
                command.strip_prefix("-argv ")
            {
                (
                    argv.to_owned(),
                    "execCommandApproval",
                    json!({"conversationId": tid, "callId": format!("exec-{uid}"),
                        "command": argv.split_whitespace().collect::<Vec<_>>(), "cwd": thread["cwd"], "parsedCmd": []}),
                )
            } else {
                let mut params = json!({ "kind": "command", "threadId": tid, "turnId": uid, "itemId": format!("exec-{uid}"),
                    "cwd": thread["cwd"], "startedAtMs": 0,
                    "availableDecisions": ["accept", "acceptForSession", "decline", "cancel"] });
                let command = if let Some(reason) = command.strip_prefix("-reason ") {
                    params["reason"] = json!(reason);
                    reason.to_owned()
                } else {
                    params["command"] = json!(command);
                    command
                };
                (command, "item/commandExecution/requestApproval", params)
            };
            let item = json!({ "type": "commandExecution", "id": format!("exec-{uid}"), "command": command,
                "cwd": thread["cwd"], "status": "inProgress" });
            self.notify(
                "item/started",
                json!({ "threadId": tid, "turnId": uid, "item": item }),
            )
            .await;
            let answer: Result<Value, RpcError> = self
                .peer()
                .await
                .request(approval_method, approval_params)
                .await;
            let decision = answer
                .ok()
                .and_then(|a| a["decision"].as_str().map(str::to_owned))
                .unwrap_or_else(|| "error".into());
            let mut item = item;
            let approved = decision.starts_with("accept") || decision.starts_with("approved");
            if let Some(cwd) = marker_cwd.filter(|_| approved) {
                let dir = cwd.join(".github");
                let result = std::fs::create_dir_all(&dir)
                    .and_then(|()| std::fs::write(dir.join("approval-marker"), b"ran"));
                item["exitCode"] = json!(if result.is_ok() { 0 } else { 1 });
                item["status"] = if result.is_ok() {
                    "completed"
                } else {
                    "failed"
                }
                .into();
            } else {
                item["status"] = if approved { "completed" } else { "declined" }.into();
            }
            self.notify(
                "item/completed",
                json!({ "threadId": tid, "turnId": uid, "item": item }),
            )
            .await;
            self.say(tid, uid, &format!("permission={decision} ")).await;
        }
        Ok(())
    }
}
