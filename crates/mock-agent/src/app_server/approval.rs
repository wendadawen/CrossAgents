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
    ) {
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
            item["status"] =
                if decision.starts_with("accept") || decision.starts_with("approved") {
                    "completed"
                } else {
                    "declined"
                }
                .into();
            self.notify(
                "item/completed",
                json!({ "threadId": tid, "turnId": uid, "item": item }),
            )
            .await;
            self.say(tid, uid, &format!("permission={decision} ")).await;
        }
    }
}
