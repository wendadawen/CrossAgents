use std::sync::atomic::Ordering;
use std::time::Duration;

use crossagents_core::{
    CoreError, DriverSession, EgressPolicy, PermissionPolicy, Prompt, StopReason, TurnOutcome,
};

use super::session::AntigravitySession;
use crate::acp::{AcpLaunch, AcpOptions, AcpSession, ImageTurnOptions};
use crate::process::{check_proxy, system_proxy_env_for};

impl AntigravitySession {
    pub(super) async fn run_image_turn(&self, prompt: &Prompt) -> Result<TurnOutcome, CoreError> {
        let cancelled = || TurnOutcome {
            stop_reason: StopReason::Cancelled,
            turn_id: None,
        };
        let interrupted = self.interrupt_image.notified();
        tokio::pin!(interrupted);
        if self.cancelled.load(Ordering::SeqCst) || self.closed.load(Ordering::SeqCst) {
            return Ok(cancelled());
        }
        // Flush the headless process before another process opens the same conversation.
        if let Some(live) = self.child.lock().await.take() {
            drop(live.stdin);
            if live
                .process
                .exit_within(Duration::from_secs(5))
                .await
                .is_none()
            {
                live.process.start_kill();
                if live
                    .process
                    .exit_within(Duration::from_secs(5))
                    .await
                    .is_none()
                {
                    return Err(CoreError::Agent(
                        "could not stop the Antigravity headless process".into(),
                    ));
                }
            }
        }

        let mut launch = AcpLaunch::from_command(&self.command, self.cwd.clone())?;
        launch.args.push("acp".into());
        if self.permission == PermissionPolicy::Bypass {
            launch.args.push("--dangerously-skip-permissions".into());
        }
        let egress = EgressPolicy::from_env(&self.env)
            .unwrap_or_else(|| EgressPolicy::default_for_provider("antigravity"));
        let extra =
            check_proxy(&self.env, Some("daily-cloudcode-pa.googleapis.com"), egress).await?;
        launch.env = system_proxy_env_for(&self.env);
        launch.env.extend(self.env.iter().cloned());
        launch.env.extend(extra);
        launch
            .env
            .push(("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into()));

        let (effective_model, effective_effort) = self.effective_model_and_effort();
        let opts = AcpOptions {
            launch,
            mcp_servers: Vec::new(),
            // Guard accepts edits through the ACP mode. Other permission requests are declined.
            permission: if self.permission == PermissionPolicy::Bypass {
                PermissionPolicy::Bypass
            } else {
                PermissionPolicy::Deny
            },
            model: effective_model,
            instructions: self.instructions.lock().expect("instructions").clone(),
            events: self.events.clone(),
        };
        let image = ImageTurnOptions {
            resume: self.conversation.lock().expect("conversation").clone(),
            effort: effective_effort,
            mode: match self.permission {
                PermissionPolicy::Bypass => None,
                PermissionPolicy::Guard => Some("accept-edits"),
                PermissionPolicy::Deny => Some("default"),
            },
        };
        let acp = tokio::select! {
            biased;
            () = &mut interrupted => return Ok(cancelled()),
            session = AcpSession::start_for_image(opts, image) => session?,
        };
        self.remember(acp.session_id());
        let send = acp.prompt_with_images(prompt);
        tokio::pin!(send);
        let outcome = tokio::select! {
            biased;
            () = &mut interrupted => {
                let _ = acp.interrupt().await;
                Ok(cancelled())
            }
            result = &mut send => result,
        };
        if outcome
            .as_ref()
            .is_ok_and(|result| result.stop_reason != StopReason::Cancelled)
        {
            self.instructions.lock().expect("instructions").take();
        }
        acp.close_image_turn().await;
        outcome
    }
}
