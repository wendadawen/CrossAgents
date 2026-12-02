use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use super::mirror::load_mirror_config;
use super::{UpdateState, Updates, configured, publish, run_install, state};

/// What the automatic install looks at, besides the window itself.
#[derive(Default)]
pub(super) struct Activity {
    /// The last keystroke, click or scroll the page reported (or when watching began).
    pub(super) last_input: Option<Instant>,
    /// The page holds something a restart would lose (a draft storage refused).
    pub(super) hold: bool,
    /// 「稍后」 was pressed: no automatic restart before this.
    pub(super) snoozed_until: Option<Instant>,
    /// Since when the window has been out of focus (or hidden), as last polled.
    pub(super) away_since: Option<Instant>,
    /// The restart notice is counting down since this moment.
    pub(super) countdown_from: Option<Instant>,
}

/// How often the update manifest is fetched: a push to main becomes a release in about 20–30
/// minutes, so a new build lands within the hour. It is a few hundred bytes; the installer
/// itself is downloaded only when the version changes.
pub(super) const CHECK_EVERY: Duration = Duration::from_secs(20 * 60);
/// Failed checks back off by doubling up to this, so an offline machine does not keep trying.
pub(super) const CHECK_BACKOFF_MAX: Duration = Duration::from_secs(4 * 60 * 60);
/// With the window in front, this long without any input counts as away.
pub(super) const IDLE_FOCUSED: Duration = Duration::from_secs(10 * 60);
/// With the window behind other windows or hidden, this long without input (and out of focus).
pub(super) const IDLE_AWAY: Duration = Duration::from_secs(2 * 60);
/// How long the restart notice counts down before installing.
pub(super) const COUNTDOWN: Duration = Duration::from_secs(10);
/// How long 「稍后」 puts the automatic restart off.
pub(super) const SNOOZE: Duration = Duration::from_secs(60 * 60);
/// How often the automatic install looks at the window and the page's activity.
const WATCH_EVERY: Duration = Duration::from_secs(15);

/// One look at everything that decides whether a downloaded update may restart the app now.
#[derive(Clone, Copy, Debug)]
pub(super) struct Moment {
    /// The 「自动安装更新」 switch.
    pub(super) enabled: bool,
    /// An update is downloaded and waiting (`ready`).
    pub(super) ready: bool,
    /// The page holds something a restart would lose.
    pub(super) hold: bool,
    /// 「稍后」 is still in force.
    pub(super) snoozed: bool,
    /// The main window is focused.
    pub(super) focused: bool,
    /// Since the last input.
    pub(super) idle: Duration,
    /// Since the window lost focus or was hidden; zero while focused.
    pub(super) away: Duration,
}

/// Whether to start the restart notice now. Drafts are already kept in storage (lib/draft.ts),
/// and agents run in the hub, not in this process, so what a restart would cut is only the
/// person's own hands: it waits for them to be gone, by focus and by input.
pub(super) fn should_auto_install(m: &Moment) -> bool {
    if !m.enabled || !m.ready || m.hold || m.snoozed {
        return false;
    }
    if m.focused {
        m.idle >= IDLE_FOCUSED
    } else {
        m.idle >= IDLE_AWAY && m.away >= IDLE_AWAY
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Countdown {
    /// Keep counting; this many whole seconds are left.
    Wait(u64),
    /// The person came back, pressed 「稍后」, or the switch went off.
    Cancel,
    Install,
}

/// Where a running restart notice stands. Any input after it began cancels it: the person is
/// back, and the idle wait starts over.
pub(super) fn countdown_step(
    started: Instant,
    now: Instant,
    last_input: Option<Instant>,
    snoozed: bool,
    enabled: bool,
) -> Countdown {
    if snoozed || !enabled || last_input.is_some_and(|input| input > started) {
        return Countdown::Cancel;
    }
    let elapsed = now.saturating_duration_since(started);
    if elapsed >= COUNTDOWN {
        Countdown::Install
    } else {
        Countdown::Wait((COUNTDOWN - elapsed).as_secs_f64().ceil() as u64)
    }
}

/// How long to sleep after a check: the usual interval, doubled per failure in a row.
pub(super) fn next_check_delay(failures: u32) -> Duration {
    let factor = 1_u32.checked_shl(failures.min(16)).unwrap_or(u32::MAX);
    CHECK_EVERY
        .checked_mul(factor)
        .unwrap_or(CHECK_BACKOFF_MAX)
        .min(CHECK_BACKOFF_MAX)
}

/// Installs a downloaded update once the person is away: a short notice counts down first,
/// and any input or 「稍后」 stops it.
pub(super) async fn watch_idle(app: AppHandle) {
    crate::lock_unpoisoned(&app.state::<Updates>().activity).last_input = Some(Instant::now());
    loop {
        tokio::time::sleep(WATCH_EVERY).await;
        let updates = app.state::<Updates>();
        let ready = crate::lock_unpoisoned(&updates.ready).is_some()
            && matches!(
                crate::lock_unpoisoned(&updates.current).as_ref(),
                Some(UpdateState::Ready { .. })
            );
        if !ready {
            continue;
        }
        let app_cfg = app.clone();
        let enabled = tauri::async_runtime::spawn_blocking(move || load_mirror_config(&app_cfg))
            .await
            .map(|cfg| cfg.auto_install)
            .unwrap_or(false);
        let window = app.get_window("main");
        let focused = window
            .as_ref()
            .is_some_and(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false));
        let now = Instant::now();
        let moment = {
            let mut activity = crate::lock_unpoisoned(&updates.activity);
            if focused {
                activity.away_since = None;
            } else if activity.away_since.is_none() {
                activity.away_since = Some(now);
            }
            if activity.snoozed_until.is_some_and(|until| until <= now) {
                activity.snoozed_until = None;
            }
            Moment {
                enabled,
                ready,
                hold: activity.hold,
                snoozed: activity.snoozed_until.is_some(),
                focused,
                idle: activity
                    .last_input
                    .map_or(Duration::ZERO, |at| now.saturating_duration_since(at)),
                away: activity
                    .away_since
                    .map_or(Duration::ZERO, |at| now.saturating_duration_since(at)),
            }
        };
        if !should_auto_install(&moment) {
            continue;
        }
        let hidden = window
            .as_ref()
            .is_none_or(|w| !w.is_visible().unwrap_or(false));
        if run_countdown(&app, &updates, moment.enabled).await {
            if hidden {
                remember_hidden_restart(&app);
            }
            if run_install(&app, &updates, None).await.is_err() {
                forget_hidden_restart(&app);
            }
        }
    }
}

/// Shows the restart notice and counts it down. True: install now.
async fn run_countdown(app: &AppHandle, updates: &Updates, auto_install: bool) -> bool {
    let started = Instant::now();
    updates
        .activity
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .countdown_from = Some(started);
    let mut shown = None;
    loop {
        let UpdateState::Ready {
            current: ready_current,
            version,
            permission_needed,
            auto_install: current_auto,
            restart_in,
        } = state(app, updates)
        else {
            return false;
        };
        let enabled = current_auto.unwrap_or(auto_install);
        let step = {
            let activity = updates.activity.lock().unwrap_or_else(|e| e.into_inner());
            if activity.countdown_from != Some(started) {
                Countdown::Cancel
            } else {
                countdown_step(
                    started,
                    Instant::now(),
                    activity.last_input,
                    activity.snoozed_until.is_some(),
                    enabled,
                )
            }
        };
        match step {
            Countdown::Wait(left) => {
                if shown != Some(left) {
                    shown = Some(left);
                    publish(
                        app,
                        updates,
                        None,
                        UpdateState::Ready {
                            current: ready_current,
                            version,
                            permission_needed,
                            auto_install: Some(enabled),
                            restart_in: Some(left),
                        },
                    );
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Countdown::Cancel => {
                {
                    let mut activity = crate::lock_unpoisoned(&updates.activity);
                    if activity.countdown_from == Some(started) {
                        activity.countdown_from = None;
                    }
                }
                if restart_in.is_some() {
                    publish(
                        app,
                        updates,
                        None,
                        UpdateState::Ready {
                            current: ready_current,
                            version,
                            permission_needed,
                            auto_install: current_auto,
                            restart_in: None,
                        },
                    );
                }
                return false;
            }
            Countdown::Install => {
                crate::lock_unpoisoned(&updates.activity).countdown_from = None;
                return true;
            }
        }
    }
}

fn hidden_restart_marker(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|dir| dir.join("update-restart-hidden"))
}

/// The window was hidden when the update restarted the app: the new process stays in the tray.
fn remember_hidden_restart(app: &AppHandle) {
    if let Some(path) = hidden_restart_marker(app) {
        let _ = path.parent().map(fs::create_dir_all);
        let _ = fs::write(path, b"1");
    }
}

fn forget_hidden_restart(app: &AppHandle) {
    if let Some(path) = hidden_restart_marker(app) {
        let _ = fs::remove_file(path);
    }
}

/// Whether this launch follows an automatic update made while the window was hidden. Reading
/// it removes it, so only the one launch right after stays hidden.
pub fn take_hidden_restart(app: &AppHandle) -> bool {
    let Some(path) = hidden_restart_marker(app) else {
        return false;
    };
    let fresh = fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(5 * 60));
    let _ = fs::remove_file(&path);
    fresh
}

/// Quitting the app installs a downloaded update (when the switch is on), so the next launch
/// is the new version without a restart in between.
pub fn install_on_exit(app: &AppHandle) {
    if !configured(app) || !load_mirror_config(app).auto_install {
        return;
    }
    let updates = app.state::<Updates>();
    let Ok(_operation) = updates.operation.try_lock() else {
        return;
    };
    let Some((update, bytes)) = crate::lock_unpoisoned(&updates.ready).take() else {
        return;
    };
    if let Err(error) = update.install(&bytes) {
        eprintln!("[updates] install on quit failed: {error}");
    }
}
