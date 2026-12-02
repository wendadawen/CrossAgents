//! How relayed content is laid out. Everything
//! here formats what someone else wrote — the person's request, a task's spec, a worker's
//! summary — plus the facts the hub knows (ids, branches, diff stats, check results).
//! How to act on it is in each role's guide (`protocol.rs`), not in these messages.

use std::fmt::Write;

use crossagents_core::{
    Agent, AgentId, CheckResult, ChecksState, Handoff, HandoffKind, LandPolicy, Run, RunStatus,
    Task,
};

use crate::project::{self, RunChecks, RunEnv};

// Kept in sync with the GUI kickoff recognizer.
const KICKOFF_SEPARATOR: &str = "\n\n---\nrun: ";

/// A run whose plan waits for the person: the lead writes the tasks, the person staffs them.
/// Without this the lead reads its guide's "do it yourself" as permission to skip the plan,
/// and no plan ever reaches the person.
const PLAN_WAITS: &str = "\nplan: the person approves it and picks who runs each task. Before you \
     change anything, call `plan_submit` with every task and what its session must do — write \
     each spec.goal so a worker who sees only it and the repository can do the work. Do not \
     start the work yourself. Answering a question, or reporting that nothing needs changing, \
     needs no plan.";

/// The dispatch protocol, appended to the lead's kickoff as a fixed section: the lead runs the
/// work by delegating, and each time it is woken to evaluate it leaves one line saying what it
/// decided. The person cannot edit it away.
pub(crate) const DISPATCH: &str = "\ndispatch: you run the work by delegating it, not by doing a \
     member's task yourself. Hand a task over with `task_create` or `task_assign` and stop \
     there: the member works it and reports back, and you check the report. Whenever you are \
     woken to look at progress, leave one line in your reply saying what you decided and what \
     comes next.";

pub(crate) fn previous_rounds(rounds: &[Run]) -> String {
    let mut out = String::new();
    if !rounds.is_empty() {
        out.push_str("\nPrevious rounds in this work group:");
    }
    for run in rounds.iter().take(5) {
        let _ = write!(
            out,
            "\n- {} · {:?} · {} · {}",
            run.title,
            run.status,
            if run.landed.is_some() {
                "landed"
            } else {
                "not landed"
            },
            run.summary
                .as_deref()
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("")
        );
    }
    out
}

/// The team note that holds the constraints every round is under (`note_write`, scope team).
pub(crate) const CONSTRAINTS_NOTE: &str = "constraints";

/// What a new round's lead starts from, read from the hub's records (never a model's summary).
pub(crate) struct Carryover {
    /// The round that asked for this one.
    pub(crate) previous: Run,
    /// The team note [`CONSTRAINTS_NOTE`], verbatim.
    pub(crate) constraints: Option<String>,
    /// What the previous round left waiting for the person.
    pub(crate) waiting: Vec<String>,
}

/// The handoff that ends a new round's kickoff: the four parts the lead needs to carry on
/// without the old conversation. `request` is this round's request, as the person wrote it.
pub(crate) fn handoff(request: &str, carry: &Carryover) -> String {
    let prev = &carry.previous;
    let mut out = String::from(
        "\n\nHandoff from the previous round (the hub wrote it from its records, not a summary):",
    );
    let _ = write!(
        out,
        "\n\n1. Goal (this round's request, as written):\n{}",
        request.trim()
    );
    out.push_str("\n\n2. Constraints in force (team note `constraints`, verbatim):\n");
    match carry.constraints.as_deref().map(str::trim) {
        Some(text) if !text.is_empty() => out.push_str(text),
        _ => out.push_str("none: the team note `constraints` is not set"),
    }
    let landing = match &prev.landed {
        Some(landed) => format!("landed on {} ({})", prev.base_branch, landed.reference),
        None => format!("not landed; run branch: {}", prev.branch),
    };
    let _ = write!(
        out,
        "\n\n3. Previous round result: \"{}\" (run {}) {:?}, {landing}.\n",
        crate::engine::first_line(&prev.title, 90),
        prev.id,
        prev.status,
    );
    match prev.summary.as_deref().map(str::trim) {
        Some(summary) if !summary.is_empty() => out.push_str(summary),
        _ => out.push_str("no summary was written"),
    }
    out.push_str("\n\n4. Open items:");
    let before = out.len();
    for text in &carry.waiting {
        let _ = write!(
            out,
            "\n- waiting for the person: {}",
            crate::engine::first_line(text, 240)
        );
    }
    // A round that failed may still have left changes on its run branch: say where they are.
    if prev.landed.is_none() && matches!(prev.status, RunStatus::Completed | RunStatus::Failed) {
        let _ = write!(
            out,
            "\n- changes not landed: the previous round's run branch {} still holds them",
            prev.branch
        );
    }
    if out.len() == before {
        out.push_str("\n- none");
    }
    out.push_str(
        "\n\nA constraint that holds for later rounds too belongs in the team note `constraints` \
         (note_write, scope team): write it there. An arrangement for this round alone does not need it.",
    );
    out
}

pub(crate) struct KickoffContext<'a> {
    pub(crate) team: &'a [Agent],
    pub(crate) default_worker: AgentId,
    pub(crate) checks: &'a Result<RunChecks, String>,
    pub(crate) env: Option<&'a RunEnv>,
    pub(crate) sessions: &'a str,
    pub(crate) busy: &'a Busy,
}

/// The run's request as the person wrote it, then the facts the lead needs.
pub(crate) fn kickoff(
    run: &Run,
    team: &[Agent],
    default_worker: AgentId,
    checks: &Result<RunChecks, String>,
    env: Option<&RunEnv>,
    sessions: &str,
    busy: &Busy,
) -> String {
    kickoff_with(
        run,
        KickoffContext {
            team,
            default_worker,
            checks,
            env,
            sessions,
            busy,
        },
        &crate::machine::current(),
    )
}

/// [`kickoff`] with the machine its toolchain line describes: a test
/// gives a fake one, and the hub gives what it probed.
pub(crate) fn kickoff_with(
    run: &Run,
    ctx: KickoffContext<'_>,
    machine: &crate::machine::Machine,
) -> String {
    let KickoffContext {
        team,
        default_worker,
        checks,
        env,
        sessions,
        busy,
    } = ctx;
    let mut out = run.request.trim().to_owned();
    out.push_str(KICKOFF_SEPARATOR);
    if run.leads_in_place() {
        if run.versioned() {
            // The lead's own directory, which the hub leaves alone.
            let _ = write!(
                out,
                "{} (run_id: {}) · you work in {} itself, on branch {}: the hub keeps no branch \
                 of its own for the run, and does not commit, stage or switch branches there. \
                 Workers you dispatch start from a snapshot of this directory in worktrees of \
                 their own; their results gather in a hub-owned integration workspace and are \
                 applied back here when the run ends (run_apply does it sooner), never committed",
                run.title,
                run.id,
                run.repo.display(),
                run.base_branch
            );
        } else {
            let _ = write!(
                out,
                "{} (run_id: {}) · {} is not under version control: tasks run one at a \
                 time directly in it, with no branches, diffs or merges, and nothing can be rolled back",
                run.title,
                run.id,
                run.repo.display()
            );
        }
        if !run.config.auto_approves() {
            out.push_str(PLAN_WAITS);
        }
        if run.versioned() {
            // The checks still run — in that very directory.
            describe_checks(&mut out, checks);
        }
    } else {
        let _ = write!(
            out,
            "{} (run_id: {}) · base branch {} · run branch {}",
            run.title, run.id, run.base_branch, run.branch
        );
        out.push_str(match run.config.policy.land {
            LandPolicy::Manual => {
                "\nlanding: the person lands it; when every task has ended, close with run_finish and \
                 do not merge into the base branch yourself"
            }
            LandPolicy::Auto => "\nlanding: you land it yourself with run_land, then run_finish",
            LandPolicy::Pr => {
                "\nlanding: you may only open a pull request (run_land mode pr), then run_finish"
            }
        });
        if !run.config.auto_approves() {
            out.push_str(PLAN_WAITS);
        }
        describe_checks(&mut out, checks);
        if let Some(env) = env {
            out.push_str(&environment(env));
        }
    }
    // What the machine the session runs on offers: a fact, so that a turn is not spent finding
    // out that `python` here is Windows' Store placeholder.
    if let Some(line) = machine.line() {
        let _ = write!(out, "\n{line}");
    }
    out.push_str(DISPATCH);
    out.push_str(&roster(team, default_worker, busy));
    if !team.iter().any(|a| a.id == default_worker) {
        // No worker was picked: tasks, if any, run on the lead's model.
        out.push_str(
            "\nno default worker on the team: a task you assign to nobody goes to a copy of you",
        );
    }
    // The workspace's sessions, for working with one of them itself.
    out.push_str(sessions);
    out
}

/// What the project's checks are, as the lead is told before it starts.
fn describe_checks(out: &mut String, checks: &Result<RunChecks, String>) {
    match checks {
        Ok(c) if c.checks.is_empty() => {
            let _ = write!(
                out,
                "\nchecks: none declared in {}; the hub will not verify this run",
                project::FILE
            );
        }
        Ok(c) => {
            let list: Vec<String> = c
                .checks
                .iter()
                .map(|c| {
                    let when = match (c.paths.as_slice(), c.level) {
                        ([], project::CheckLevel::Land) => String::new(),
                        ([], project::CheckLevel::Task) => " (also on every task)".to_owned(),
                        (paths, project::CheckLevel::Land) => {
                            format!(" (when {} changes)", paths.join(", "))
                        }
                        (paths, project::CheckLevel::Task) => format!(
                            " (when {} changes; also on every task that changes it)",
                            paths.join(", ")
                        ),
                    };
                    format!("`{}`{when}", c.command)
                })
                .collect();
            let tasks = if c.checks.iter().any(|c| c.level == project::CheckLevel::Task) {
                " The ones marked for every task also run on each task the hub verifies, \
                 after its spec.acceptance: do not repeat them there."
            } else {
                ""
            };
            let _ = write!(
                out,
                "\nchecks ({}): before you land or finish with changes, the hub runs {} in \
                 your checkout; they must pass. It runs them itself, in your build \
                 directory: run only the tests your change needs, and let any build or test \
                 you started finish before you call run_finish or run_land. Checks that \
                 passed on a commit do not run again on it.{tasks} Each check gets the \
                 changed files in {}",
                project::FILE,
                list.join(", "),
                project::CHANGED_FILES_ENV
            );
        }
        Err(e) => {
            let _ = write!(
                out,
                "\nchecks: {e}; landing and finishing are refused until it is fixed"
            );
        }
    }
}

/// What the run's checkout sets in its agents' and checks' environment, and from where; a
/// variable presets disagree on is named, since it is left unset.
fn environment(env: &RunEnv) -> String {
    let mut out = String::new();
    if !env.vars.is_empty() {
        let vars: Vec<String> = env
            .vars
            .iter()
            .map(|v| format!("{}={} ({})", v.name, v.value, v.source))
            .collect();
        let _ = write!(out, "\nbuild env: {}", vars.join(", "));
    }
    for c in &env.conflicts {
        let _ = write!(
            out,
            "\nbuild env: {} left unset: presets {} set it differently ({} can settle it in [run.env])",
            c.name,
            c.presets.join(", "),
            project::FILE
        );
    }
    out
}

/// How far the project's checks verified `run`, for the lead's landing and finishing.
pub(crate) fn verification(run: &Run) -> Option<String> {
    Some(match run.checks_state? {
        ChecksState::NotConfigured => {
            format!("not configured in {}: nothing was verified", project::FILE)
        }
        ChecksState::NotApplicable { declared } => format!(
            "none of the {declared} declared in {} applies to this change: nothing was verified",
            project::FILE
        ),
        ChecksState::Ran => checks(&run.checks),
    })
}

/// Task keys each teammate holds now (as worker or reviewer), across active runs.
pub(crate) type Busy = std::collections::HashMap<AgentId, Vec<String>>;

/// The team, for picking assignees: name · model (reasoning effort) · idle or what it is on.
pub(crate) fn roster(team: &[Agent], default_worker: AgentId, busy: &Busy) -> String {
    let line = |a: &Agent| {
        let model = a.model.as_deref().unwrap_or(&a.plugin);
        let mut s = format!("- {} — {model}", a.name);
        if let Some(effort) = a.config.get("effort").and_then(|v| v.as_str()) {
            let _ = write!(s, " (effort {effort})");
        }
        match busy.get(&a.id).filter(|keys| !keys.is_empty()) {
            Some(keys) => {
                let keys: Vec<String> = keys.iter().map(|k| format!("#{k}")).collect();
                let _ = write!(s, " · busy on {}", keys.join(", "));
            }
            None => s.push_str(" · idle"),
        }
        if a.id == default_worker {
            s.push_str(" (default)");
        }
        s
    };
    // One list: who works on a task and who reviews one is decided per task, not by how a
    // session was made.
    if team.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = team.iter().map(line).collect();
    let n = team.len();
    format!(
        "\nteam (name one as a task's assignee or reviewer): each teammate does one task at a time, so {n} teammate(s) run at most {n} task(s) at once; a task with no assignee goes to whoever is idle (the default one first), and waits when all are busy. A review takes nobody away from their task.\n{}",
        lines.join("\n")
    )
}

fn list(out: &mut String, title: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    let _ = writeln!(out, "{title}:");
    for item in items {
        let _ = writeln!(out, "  - {item}");
    }
}

/// A task as its issuer specified it. The `task_id:` line is what task tools take.
pub(crate) fn task(task: &Task) -> String {
    let spec = &task.spec;
    let mut out = format!(
        "Task #{} — {}\ntask_id: {}\n\n{}\n\n",
        task.key,
        task.title,
        task.id,
        spec.goal.trim()
    );
    if let Some(schema) = &spec.result_schema {
        let _ = writeln!(
            out,
            "Result schema (task_complete requires result matching this JSON Schema):\n{schema}\n"
        );
    }
    list(&mut out, "Files you may change", &spec.scope.allow);
    list(&mut out, "Files you must not change", &spec.scope.deny);
    list(&mut out, "Interfaces", &spec.interfaces);
    list(&mut out, "Read first", &spec.references);
    if !spec.acceptance.is_empty() {
        out.push_str("Checks (run by the hub when you report done):\n");
        for command in &spec.acceptance {
            let _ = writeln!(out, "  $ {command}");
        }
    }
    if !task.depends_on.is_empty() {
        let _ = writeln!(
            out,
            "After: {}",
            task.depends_on
                .iter()
                .map(|d| format!("#{d}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if let Some(next) = &task.spec.next {
        let _ = writeln!(out, "Next when accepted: {next}");
    }
    if let Some(back) = &task.spec.on_reject {
        let _ = writeln!(out, "Sent back to: {back}");
    }
    if let Some(branch) = &task.branch {
        let _ = writeln!(out, "Branch: {branch}");
    }
    out.trim_end().to_owned()
}

/// A task as its worker gets it: the spec, and how the work ends. Said here too because a
/// worker that learned it only from its session instructions may forget it after a long
/// turn.
pub(crate) fn assignment(task: &Task) -> String {
    assignment_with(task, &crate::machine::current())
}

/// [`assignment`] with the machine its toolchain line describes: a
/// test gives a fake one, and the hub gives what it probed.
pub(crate) fn assignment_with(task: &Task, machine: &crate::machine::Machine) -> String {
    let mut out = format!(
        "{}\n\nWhen done, report with `task_complete` (this task_id and a summary); a turn that \
         ends without a report leaves the task stalled.",
        self::task(task)
    );
    // What the machine the worker runs on offers.
    if let Some(line) = machine.line() {
        let _ = write!(out, "\n\n{line}");
    }
    out
}

/// A task as the worker it was handed to gets it: the assignment, then the handoff card —
/// who had it, why it moved, what they changed and left open. A first assignment is the
/// assignment alone.
pub(crate) fn handover(task: &Task, card: &Handoff) -> String {
    handover_with(task, card, &crate::machine::current())
}

/// [`handover`] with the machine its toolchain line describes.
pub(crate) fn handover_with(task: &Task, card: &Handoff, machine: &crate::machine::Machine) -> String {
    let mut out = assignment_with(task, machine);
    if card.kind == HandoffKind::Assign && card.reason.is_none() {
        return out;
    }
    let kind = match card.kind {
        HandoffKind::Assign => "assigned",
        HandoffKind::Reassign => "reassigned",
        HandoffKind::Reroute => "rerouted",
    };
    let _ = write!(
        out,
        "\n\n---\nhandoff: {} → {} ({kind})\n",
        card.from_name.as_deref().unwrap_or("?"),
        card.to_label()
    );
    if let Some(reason) = &card.reason {
        let _ = writeln!(out, "why: {}", reason.trim());
    }
    if card.kind != HandoffKind::Assign {
        out.push_str("Someone already worked on this; their work is in your working directory.\n");
    }
    work_so_far(
        &mut out,
        task,
        WorkSoFar {
            files: (card.kind != HandoffKind::Assign).then_some(card.files.as_slice()),
            files_title: "Files they changed",
            summary: card.summary.as_deref(),
            summary_title: "Their last word",
            decisions: &card.decisions,
            open_questions: &card.open_questions,
        },
    );
    out.trim_end().to_owned()
}

/// The facts a handoff card carries about the work so far, as [`work_so_far`] writes them.
struct WorkSoFar<'a> {
    /// `None`: not said (a first assignment, whose files are the spec's).
    files: Option<&'a [String]>,
    files_title: &'a str,
    summary: Option<&'a str>,
    summary_title: &'a str,
    decisions: &'a [String],
    open_questions: &'a [String],
}

fn work_so_far(out: &mut String, task: &Task, facts: WorkSoFar<'_>) {
    if let Some(files) = facts.files {
        if files.is_empty() {
            let _ = writeln!(out, "{}: none that the hub could see", facts.files_title);
        } else {
            list(out, facts.files_title, files);
        }
    }
    if let Some(summary) = facts.summary {
        let _ = writeln!(out, "{}: {}", facts.summary_title, summary.trim());
    }
    // The spec's interfaces are in the assignment already.
    let decisions: Vec<String> = facts
        .decisions
        .iter()
        .filter(|d| !task.spec.interfaces.contains(d))
        .cloned()
        .collect();
    list(out, "Decided since (keep to it)", &decisions);
    list(
        out,
        "Open questions (asked, not answered; task_ask again if you need them)",
        facts.open_questions,
    );
}

/// What the hub knows about a worker's work so far, for a new session of that same worker
/// ([`rework_opening`]): the same facts a handoff card carries.
#[derive(Debug, Clone, Default)]
pub(crate) struct ReworkFacts {
    /// The files changed in the working directory, committed or not.
    pub(crate) files: Vec<String>,
    /// What the worker said when it last reported the task done.
    pub(crate) summary: Option<String>,
    /// The spec's interfaces, then the issuer's earlier rework notes.
    pub(crate) decisions: Vec<String>,
    pub(crate) open_questions: Vec<String>,
}

/// The first message of a new model session of the same worker, when its work came back and
/// the session it had was over the context threshold: the
/// assignment, the work so far as the hub's records have it (not a summary a model wrote),
/// then `returned` — what the worker would have been sent in its old session: the failed
/// checks or the review's findings, and the rework footer.
pub(crate) fn rework_opening(task: &Task, facts: &ReworkFacts, context: u64, returned: &str) -> String {
    rework_opening_with(task, facts, context, returned, &crate::machine::current())
}

/// [`rework_opening`] with the machine its toolchain line describes.
pub(crate) fn rework_opening_with(
    task: &Task,
    facts: &ReworkFacts,
    context: u64,
    returned: &str,
    machine: &crate::machine::Machine,
) -> String {
    let mut out = assignment_with(task, machine);
    let _ = write!(
        out,
        "\n\n---\nnew session: you already worked on this task, in an earlier session whose \
         context had reached {context} tokens, so the hub started this one for the rework. \
         Your work is still in your working directory, unchanged; what follows is the hub's \
         record of it. Read the files you need rather than starting over.\n"
    );
    work_so_far(
        &mut out,
        task,
        WorkSoFar {
            files: Some(&facts.files),
            files_title: "Files you changed so far",
            summary: facts.summary.as_deref(),
            summary_title: "What you reported when you delivered it",
            decisions: &facts.decisions,
            open_questions: &facts.open_questions,
        },
    );
    out.push_str("\n---\nWhy it came back:\n\n");
    out.push_str(returned.trim());
    out
}

/// `#key (task id …)`, how task messages to an issuer name the task.
pub(crate) fn task_ref(task: &Task) -> String {
    format!("#{} ({})", task.key, task.id)
}

/// What the hub knows about a finished attempt, after the worker's own words.
pub(crate) fn facts(task: &Task) -> String {
    let mut out = format!("---\ntask {}", task_ref(task));
    if let Some(branch) = &task.branch {
        let _ = write!(out, " · branch {branch}");
    }
    if let Some(dir) = &task.worktree {
        let _ = write!(out, "\nworktree: {}", dir.display());
    }
    match task.report.diff_stat.as_deref().map(str::trim) {
        Some(stat) if !stat.is_empty() => {
            let _ = write!(out, "\nchanges:\n{stat}");
        }
        _ => out.push_str("\nchanges: none"),
    }
    if !task.report.checks.is_empty() {
        let _ = write!(out, "\nchecks: {}", checks(&task.report.checks));
    }
    out
}

/// "2/2 passed", or the first failure with its output.
pub(crate) fn checks(checks: &[CheckResult]) -> String {
    let passed = checks.iter().filter(|c| c.passed).count();
    match checks.iter().find(|c| !c.passed) {
        None => format!("{passed}/{} passed", checks.len()),
        Some(bad) => format!(
            "{passed}/{} passed; failed: $ {} (exit {})\n{}",
            checks.len(),
            bad.command,
            bad.exit_code.map_or("none".into(), |c| c.to_string()),
            bad.output
        ),
    }
}

#[cfg(test)]
mod tests;
