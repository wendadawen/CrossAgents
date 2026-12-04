//! Plan validation and scheduling rules.

use std::collections::{HashMap, HashSet};

use crossagents_core::{AgentId, PlannedTask, Scope, Task, TaskSpec, TaskStatus};

pub(crate) const KEY_MIN: usize = 1;
pub(crate) const KEY_MAX: usize = 24;
/// ASCII characters allowed in task keys, also used in the public schema's character class.
/// Keep the literal hyphen last so it cannot introduce a range in that class.
pub(crate) const KEY_CHARS: &str = "abcdefghijklmnopqrstuvwxyz0123456789-";
pub(crate) const KEY_RESERVED: &str = crate::workspace::SHARED_TARGETS;

/// Wire shape accepted from LLM tool calls (`plan_submit`, `task_create`) where
/// `assignee` and `reviewer` may be teammate names or agent ids before boundary resolution.
#[derive(Debug, Clone, serde::Deserialize)]
pub(crate) struct PlannedTaskInput {
    pub key: String,
    pub title: String,
    pub spec: TaskSpec,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub reviewer: Option<String>,
    #[serde(default = "yes")]
    pub fresh: bool,
    #[serde(default)]
    pub restore: bool,
    #[serde(default = "yes")]
    pub reviewer_fresh: bool,
}

fn yes() -> bool {
    true
}

impl PlannedTaskInput {
    pub(crate) fn into_planned(
        self,
        assignee: Option<AgentId>,
        reviewer: Option<AgentId>,
    ) -> PlannedTask {
        PlannedTask {
            key: self.key,
            title: self.title,
            spec: self.spec,
            depends_on: self.depends_on,
            assignee,
            reviewer,
            fresh: self.fresh,
            restore: self.restore,
            reviewer_fresh: self.reviewer_fresh,
        }
    }
}

/// Builds the combined `PlannedTask` set for validating `new` tasks against already-existing ones.
pub(crate) fn validation_set(new: &[PlannedTaskInput], existing: &[Task]) -> Vec<PlannedTask> {
    let mut check: Vec<PlannedTask> = new
        .iter()
        .cloned()
        .map(|t| t.into_planned(None, None))
        .collect();
    for task in existing {
        if !check.iter().any(|t| t.key == task.key) {
            check.push(PlannedTask {
                key: task.key.clone(),
                title: task.title.clone(),
                spec: TaskSpec {
                    goal: "existing".into(),
                    ..task.spec.clone()
                },
                depends_on: Vec::new(),
                assignee: None,
                reviewer: None,
                fresh: true,
                restore: false,
                reviewer_fresh: true,
            });
        }
    }
    check
}

/// Checks a submitted plan; the error lists every problem so the planner can fix them in
/// one go.
pub(crate) fn validate(tasks: &[PlannedTask]) -> Result<(), String> {
    let mut problems = Vec::new();
    if tasks.is_empty() {
        problems.push("the plan has no tasks".to_owned());
    }
    let mut keys = HashSet::new();
    for task in tasks {
        let key = &task.key;
        if !valid_key(key) {
            problems.push(format!(
                "task key {key:?} must be {KEY_MIN}-{KEY_MAX} characters of a-z, 0-9 and -"
            ));
        }
        // Its worktree would be `<run>/targets`, where every worktree of the run builds.
        if key == KEY_RESERVED {
            problems.push(format!(
                "task key {key:?} is taken by the build directories; choose another"
            ));
        }
        if !keys.insert(key.as_str()) {
            problems.push(format!("duplicate task key {key:?}"));
        }
        if task.title.trim().is_empty() {
            problems.push(format!("task {key:?} needs a title"));
        }
        if task.spec.goal.trim().is_empty() {
            problems.push(format!("task {key:?} needs spec.goal"));
        }
    }
    for task in tasks {
        for dep in &task.depends_on {
            if dep == &task.key {
                problems.push(format!("task {:?} depends on itself", task.key));
            } else if !keys.contains(dep.as_str()) {
                problems.push(format!(
                    "task {:?} depends on unknown task {dep:?}",
                    task.key
                ));
            }
        }
    }
    // A later stage starts only once this one has ended, so waiting for a task in it would
    // never end.
    let stages: HashMap<&str, Option<u32>> = tasks
        .iter()
        .map(|t| (t.key.as_str(), t.spec.stage))
        .collect();
    for task in tasks {
        let Some(own) = task.spec.stage else {
            continue;
        };
        for dep in &task.depends_on {
            let Some(Some(dep_stage)) = stages.get(dep.as_str()).copied() else {
                continue;
            };
            if dep_stage > own {
                problems.push(format!(
                    "task {:?} (stage {own}) depends on {dep:?} (stage {dep_stage}), which starts only after stage {own} has ended",
                    task.key
                ));
            }
        }
    }
    if problems.is_empty()
        && let Some(cycle) = find_cycle(tasks)
    {
        problems.push(format!("dependency cycle: {}", cycle.join(" -> ")));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

fn valid_key(key: &str) -> bool {
    (KEY_MIN..=KEY_MAX).contains(&key.len()) && key.chars().all(|c| KEY_CHARS.contains(c))
}

fn find_cycle(tasks: &[PlannedTask]) -> Option<Vec<String>> {
    let deps: HashMap<&str, &[String]> = tasks
        .iter()
        .map(|t| (t.key.as_str(), t.depends_on.as_slice()))
        .collect();
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Visiting,
        Done,
    }
    fn visit<'a>(
        key: &'a str,
        deps: &HashMap<&'a str, &'a [String]>,
        marks: &mut HashMap<&'a str, Mark>,
        path: &mut Vec<&'a str>,
    ) -> Option<Vec<String>> {
        match marks.get(key) {
            Some(Mark::Done) => return None,
            Some(Mark::Visiting) => {
                let start = path.iter().position(|k| *k == key).unwrap_or(0);
                let mut cycle: Vec<String> = path[start..].iter().map(|k| k.to_string()).collect();
                cycle.push(key.to_owned());
                return Some(cycle);
            }
            None => {}
        }
        marks.insert(key, Mark::Visiting);
        path.push(key);
        for dep in deps.get(key).copied().unwrap_or_default() {
            if let Some(cycle) = visit(dep, deps, marks, path) {
                return Some(cycle);
            }
        }
        path.pop();
        marks.insert(key, Mark::Done);
        None
    }
    let mut marks = HashMap::new();
    for task in tasks {
        if let Some(cycle) = visit(&task.key, &deps, &mut marks, &mut Vec::new()) {
            return Some(cycle);
        }
    }
    None
}

/// The literal directory/file prefix of a glob pattern.
fn literal_prefix(pattern: &str) -> &str {
    let end = pattern.find(['*', '?', '[', '{']).unwrap_or(pattern.len());
    pattern[..end].trim_start_matches("./")
}

/// Whether two tasks may touch the same files. An empty `allow` means "anything".
pub(crate) fn scopes_overlap(a: &Scope, b: &Scope) -> bool {
    if a.allow.is_empty() || b.allow.is_empty() {
        return true;
    }
    a.allow.iter().any(|pa| {
        b.allow.iter().any(|pb| {
            let (x, y) = (literal_prefix(pa), literal_prefix(pb));
            x.starts_with(y) || y.starts_with(x)
        })
    })
}

/// Keys of planned tasks whose `scope.allow` is empty. The scheduler reads an empty allow as
/// "may touch any file" ([`scopes_overlap`]), so such a task never runs beside another one:
/// a plan that wants parallelism lists the files each task will change.
pub(crate) fn empty_scope_keys(tasks: &[PlannedTask]) -> Vec<&str> {
    tasks
        .iter()
        .filter(|t| t.spec.scope.allow.is_empty())
        .map(|t| t.key.as_str())
        .collect()
}

/// Who may take a task: the run's default worker and its team.
#[derive(Debug, Clone)]
pub(crate) struct Roster {
    /// The run's default worker: first choice for a task with no `worker_template`.
    pub(crate) default: AgentId,
    /// The current automatic seats, in order.
    pub(crate) team: Vec<AgentId>,
    /// The current lead may also be explicitly assigned a task.
    pub(crate) lead: Option<AgentId>,
    /// A directory outside version control is one place: one task at a time, whoever it is.
    pub(crate) serial: bool,
}

impl Roster {
    /// The members unassigned tasks go to, the default worker first.
    pub(crate) fn candidates(&self) -> Vec<AgentId> {
        let mut out = Vec::new();
        if self.team.contains(&self.default) {
            out.push(self.default);
        }
        for id in &self.team {
            if !out.contains(id) {
                out.push(*id);
            }
        }
        out
    }

    pub(crate) fn admits(&self, id: AgentId) -> bool {
        self.team.contains(&id) || self.lead == Some(id)
    }
}

/// A task that can start, and the teammate who takes it: its own `worker_template`, or, when
/// it names nobody, the first idle member (the default worker if it is idle).
#[derive(Debug)]
pub(crate) struct Ready<'a> {
    pub(crate) task: &'a Task,
    pub(crate) member: AgentId,
}

/// Tasks that can start now: pending, every dependency merged, every earlier stage ended (see
/// [`crate::stage`]), no scope overlap with work in progress or with each other, and a member
/// free to take it: each member does one task at a time (a review occupies only its
/// reviewer, and the worker when that is the teammate itself).
pub(crate) fn ready_tasks<'a>(tasks: &'a [Task], roster: &Roster) -> Vec<Ready<'a>> {
    let merged: HashSet<&str> = tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Merged)
        .map(|t| t.key.as_str())
        .collect();
    // Work in progress and who does it; tasks picked in this pass join it.
    let mut active: Vec<(&Task, Option<AgentId>)> = tasks
        .iter()
        .filter(|t| t.status != TaskStatus::Pending && !t.status.is_terminal())
        .map(|t| (t, t.assignee))
        .collect();
    let mut ready = Vec::new();
    for task in tasks.iter().filter(|t| t.status == TaskStatus::Pending) {
        // A task split off another works in its own worktree and merges back into it: the
        // tasks it came from neither block it nor occupy its member (they wait for it).
        let others: Vec<&(&Task, Option<AgentId>)> = active
            .iter()
            .filter(|(other, _)| !is_ancestor(tasks, other, task))
            .collect();
        if roster.serial && !others.is_empty() {
            continue;
        }
        let deps_done = task.depends_on.iter().all(|d| merged.contains(d.as_str()));
        let clashes = others
            .iter()
            .any(|(other, _)| scopes_overlap(&task.spec.scope, &other.spec.scope));
        if !deps_done || clashes || !crate::stage::released(tasks, task.spec.stage) {
            continue;
        }
        // A teammate is one person on one task at a time. A task in review occupies its
        // worker too when that is the teammate itself: it stays on the task, in its
        // segment, to answer the review. The task a part was split off is no obstacle to
        // the part's scope (above), but its teammate is occupied all the same: the part
        // goes to someone else.
        let busy = |id: AgentId| active.iter().any(|(_, who)| *who == Some(id));
        let member = match task.worker_template {
            Some(id) => (roster.admits(id) && !busy(id)).then_some(id),
            None => roster.candidates().into_iter().find(|id| !busy(*id)),
        };
        let Some(member) = member else { continue };
        active.push((task, Some(member)));
        ready.push(Ready { task, member });
    }
    ready
}

/// Whether `ancestor` is `task`'s parent, or its parent's, and so on.
fn is_ancestor(tasks: &[Task], ancestor: &Task, task: &Task) -> bool {
    let mut current = task.parent;
    let mut steps = 0;
    while let Some(id) = current {
        if id == ancestor.id {
            return true;
        }
        current = tasks.iter().find(|t| t.id == id).and_then(|t| t.parent);
        steps += 1;
        if steps > tasks.len() {
            return false;
        }
    }
    false
}

/// Pending tasks that can never run because a dependency failed or was cancelled.
pub(crate) fn blocked_tasks(tasks: &[Task]) -> Vec<&Task> {
    let dead: HashSet<&str> = tasks
        .iter()
        .filter(|t| matches!(t.status, TaskStatus::Failed | TaskStatus::Cancelled))
        .map(|t| t.key.as_str())
        .collect();
    tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Pending)
        .filter(|t| t.depends_on.iter().any(|d| dead.contains(d.as_str())))
        .collect()
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use crossagents_core::{RunId, TaskId, TaskReport, TaskSpec};

    use super::*;

    fn planned(key: &str, deps: &[&str]) -> PlannedTask {
        PlannedTask {
            key: key.into(),
            title: key.into(),
            spec: TaskSpec {
                goal: "g".into(),
                acceptance: vec!["true".into()],
                ..Default::default()
            },
            depends_on: deps.iter().map(|d| d.to_string()).collect(),
            assignee: None,
            reviewer: None,
            fresh: true,
            restore: false,
            reviewer_fresh: true,
        }
    }

    fn task(key: &str, status: TaskStatus, allow: &[&str], deps: &[&str]) -> Task {
        Task {
            parent: None,
            issuer: None,
            progress: None,
            handoffs: Vec::new(),
            id: TaskId::new(),
            run_id: RunId::new(),
            key: key.into(),
            title: key.into(),
            spec: TaskSpec {
                goal: "g".into(),
                scope: Scope {
                    allow: allow.iter().map(|a| a.to_string()).collect(),
                    deny: vec![],
                },
                ..Default::default()
            },
            depends_on: deps.iter().map(|d| d.to_string()).collect(),
            assignee: None,
            reviewer: None,
            worker_template: None,
            reviewer_template: None,
            worker_fresh: true,
            worker_restore: false,
            worker_session: None,
            reviewer_session: None,
            model: None,
            effort: None,
            reviewer_fresh: true,
            status,
            attempts: 0,
            runs: Vec::new(),
            nudges: 0,
            branch: None,
            worktree: None,
            report: TaskReport::default(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn validates_plans() {
        assert!(validate(&[planned("a", &[]), planned("b", &["a"])]).is_ok());
        assert!(validate(&[]).is_err());
        let err =
            validate(&[planned("a", &["x"]), planned("a", &[]), planned("Bad", &[])]).unwrap_err();
        assert!(err.contains("unknown task \"x\""), "{err}");
        assert!(err.contains("duplicate task key"), "{err}");
        assert!(err.contains("\"Bad\""), "{err}");
        // Acceptance commands are optional: the issuer checks the result (H1).
        let mut no_check = planned("c", &[]);
        no_check.spec.acceptance.clear();
        assert!(validate(&[no_check]).is_ok());
        // The build directories live in `<run>/targets`, so no task may be called that.
        let err = validate(&[planned("targets", &[])]).unwrap_err();
        assert!(err.contains("build directories"), "{err}");
    }

    #[test]
    fn detects_cycles() {
        let err = validate(&[
            planned("a", &["c"]),
            planned("b", &["a"]),
            planned("c", &["b"]),
        ])
        .unwrap_err();
        assert!(err.contains("cycle"), "{err}");
    }

    #[test]
    fn scope_overlap() {
        let s = |allow: &[&str]| Scope {
            allow: allow.iter().map(|a| a.to_string()).collect(),
            deny: vec![],
        };
        assert!(scopes_overlap(&s(&[]), &s(&["src/a.rs"])));
        assert!(scopes_overlap(&s(&["src/**"]), &s(&["src/auth/mod.rs"])));
        assert!(!scopes_overlap(&s(&["src/auth/**"]), &s(&["docs/**"])));
        assert!(!scopes_overlap(&s(&["./web/*.ts"]), &s(&["server/*.rs"])));
    }

    #[test]
    fn empty_scopes_are_listed_for_the_planner() {
        let mut scoped = planned("b", &[]);
        scoped.spec.scope = Scope {
            allow: vec!["src/b/**".into()],
            deny: vec![],
        };
        let tasks = [planned("a", &[]), scoped, planned("c", &[])];
        assert_eq!(empty_scope_keys(&tasks), ["a", "c"]);
        // An empty allow still overlaps everything, which is why the planner is warned.
        assert!(scopes_overlap(&tasks[0].spec.scope, &tasks[1].spec.scope));
    }

    fn keys(v: Vec<Ready>) -> Vec<String> {
        v.iter().map(|r| r.task.key.clone()).collect()
    }

    fn roster(default: AgentId, team: &[AgentId]) -> Roster {
        Roster {
            default,
            team: team.to_vec(),
            lead: None,
            serial: false,
        }
    }

    fn team_of(n: usize) -> Vec<AgentId> {
        (0..n).map(|_| AgentId::new()).collect()
    }

    #[test]
    fn schedules_by_deps_and_scope() {
        let tasks = vec![
            task("a", TaskStatus::Merged, &["a/**"], &[]),
            task("b", TaskStatus::Pending, &["b/**"], &["a"]),
            task("c", TaskStatus::Pending, &["c/**"], &["b"]),
            task("d", TaskStatus::Pending, &["b/x"], &[]),
            task("e", TaskStatus::Pending, &["e/**"], &[]),
        ];
        let team = team_of(3);
        // d overlaps b, which comes first.
        assert_eq!(keys(ready_tasks(&tasks, &roster(team[0], &team))), ["b", "e"]);
        // One member: one task at a time.
        assert_eq!(keys(ready_tasks(&tasks, &roster(team[0], &team[..1]))), ["b"]);

        let mut running = tasks.clone();
        running[1].status = TaskStatus::Running;
        running[1].assignee = Some(team[0]);
        assert_eq!(keys(ready_tasks(&running, &roster(team[0], &team))), ["e"]);
    }

    #[test]
    fn each_member_does_one_task_at_a_time() {
        let team = team_of(2);
        let mut tasks = vec![
            task("a", TaskStatus::Pending, &["a/**"], &[]),
            task("b", TaskStatus::Pending, &["b/**"], &[]),
            task("c", TaskStatus::Pending, &["c/**"], &[]),
        ];
        // Unassigned tasks go to the default worker first, then the next idle member; the
        // third waits: two people, two tasks.
        let ready = ready_tasks(&tasks, &roster(team[1], &team));
        assert_eq!(keys(ready_tasks(&tasks, &roster(team[1], &team))), ["a", "b"]);
        assert_eq!((ready[0].member, ready[1].member), (team[1], team[0]));

        // Named tasks occupy their member; the busy one waits though others are idle.
        tasks[0].worker_template = Some(team[0]);
        tasks[1].worker_template = Some(team[0]);
        tasks[2].worker_template = Some(team[1]);
        assert_eq!(keys(ready_tasks(&tasks, &roster(team[0], &team))), ["a", "c"]);

        // A running task occupies its actual worker.
        tasks[0].status = TaskStatus::Running;
        tasks[0].worker_template = None;
        tasks[0].assignee = Some(team[0]);
        tasks[1].worker_template = None;
        let ready = ready_tasks(&tasks, &roster(team[0], &team));
        assert_eq!(keys(ready_tasks(&tasks, &roster(team[0], &team))), ["b"]);
        assert_eq!(ready[0].member, team[1]);

        // A review occupies nobody...
        tasks[0].status = TaskStatus::Reviewing;
        tasks[0].assignee = None;
        tasks[1].worker_template = Some(team[0]);
        assert_eq!(keys(ready_tasks(&tasks, &roster(team[0], &team))), ["b", "c"]);
        // ...but the worker itself stays on its task while it is reviewed.
        tasks[0].assignee = Some(team[0]);
        assert_eq!(keys(ready_tasks(&tasks, &roster(team[0], &team))), ["c"]);
    }

    #[test]
    fn a_running_task_occupies_its_actual_worker_even_if_the_preference_differs() {
        let team = team_of(2);
        let mut active = task("a", TaskStatus::Running, &["a/**"], &[]);
        active.worker_template = Some(team[0]);
        active.assignee = Some(team[1]);
        let tasks = [active, task("b", TaskStatus::Pending, &["b/**"], &[])];
        let ready = ready_tasks(&tasks, &roster(team[0], &team));
        assert_eq!(keys(ready_tasks(&tasks, &roster(team[0], &team))), ["b"]);
        assert_eq!(ready[0].member, team[0]);
    }

    #[test]
    fn a_lead_only_roster_is_one_implicit_member() {
        let lead_copy = AgentId::new();
        let tasks = vec![
            task("a", TaskStatus::Pending, &["a/**"], &[]),
            task("b", TaskStatus::Pending, &["b/**"], &[]),
        ];
        assert_eq!(keys(ready_tasks(&tasks, &roster(lead_copy, &[lead_copy]))), ["a"]);
        assert!(ready_tasks(&tasks, &roster(lead_copy, &[])).is_empty());
    }

    #[test]
    fn outsiders_do_not_get_tasks_and_the_lead_may_be_explicitly_assigned() {
        let team = team_of(1);
        let outsider = AgentId::new();
        let mut tasks = vec![
            task("a", TaskStatus::Pending, &["a/**"], &[]),
            task("b", TaskStatus::Pending, &["b/**"], &[]),
            task("c", TaskStatus::Pending, &["c/**"], &[]),
        ];
        tasks[0].worker_template = Some(outsider);
        tasks[1].worker_template = Some(outsider);
        let roster = roster(team[0], &team);
        assert_eq!(keys(ready_tasks(&tasks, &roster)), ["c"]);
        let roster = Roster { lead: Some(outsider), ..roster };
        assert_eq!(keys(ready_tasks(&tasks, &roster)), ["a", "c"]);
    }

    #[test]
    fn a_split_task_ignores_its_ancestors_files_but_not_their_teammate() {
        let team = team_of(2);
        let mut parent = task("p", TaskStatus::Running, &["p/**"], &[]);
        parent.worker_template = Some(team[0]);
        parent.assignee = Some(team[0]);
        let mut child = task("c", TaskStatus::Pending, &["p/sub/**"], &[]);
        child.parent = Some(parent.id);
        // Its files overlap the parent's, which is no obstacle; with no one named it goes to
        // a teammate other than the one who split it off.
        let tasks = vec![parent.clone(), child.clone()];
        let ready = ready_tasks(&tasks, &roster(team[0], &team));
        assert_eq!(keys(ready_tasks(&tasks, &roster(team[0], &team))), ["c"]);
        assert_eq!(ready[0].member, team[1]);
        // Named for the teammate who has the parent, it waits: that one is on the parent.
        child.worker_template = Some(team[0]);
        let tasks = vec![parent, child];
        assert!(ready_tasks(&tasks, &roster(team[0], &team)).is_empty());
    }

    #[test]
    fn a_directory_without_version_control_is_one_task_at_a_time() {
        let team = team_of(3);
        let tasks = vec![
            task("a", TaskStatus::Pending, &["a/**"], &[]),
            task("b", TaskStatus::Pending, &["b/**"], &[]),
        ];
        let mut r = roster(team[0], &team);
        r.serial = true;
        assert_eq!(keys(ready_tasks(&tasks, &r)), ["a"]);
    }

    #[test]
    fn later_stages_wait_for_earlier_ones() {
        let team = team_of(3);
        let r = roster(team[0], &team);
        let mut tasks = vec![
            task("a", TaskStatus::Pending, &["a/**"], &[]),
            task("b", TaskStatus::Pending, &["b/**"], &[]),
            task("c", TaskStatus::Pending, &["c/**"], &[]),
        ];
        tasks[0].spec.stage = Some(1);
        tasks[1].spec.stage = Some(1);
        tasks[2].spec.stage = Some(2);
        // c depends on nothing and shares no files, but stage 1 has not ended.
        assert_eq!(keys(ready_tasks(&tasks, &r)), ["a", "b"]);
        tasks[0].status = TaskStatus::Merged;
        assert_eq!(keys(ready_tasks(&tasks, &r)), ["b"]);
        // Ended is enough, whatever it came to.
        tasks[1].status = TaskStatus::Cancelled;
        assert_eq!(keys(ready_tasks(&tasks, &r)), ["c"]);
    }

    #[test]
    fn rejects_a_dependency_on_a_later_stage() {
        let mut first = planned("a", &["b"]);
        first.spec.stage = Some(1);
        let mut second = planned("b", &[]);
        second.spec.stage = Some(2);
        let err = validate(&[first, second]).unwrap_err();
        assert!(err.contains("stage 1") && err.contains("stage 2"), "{err}");

        let mut first = planned("a", &[]);
        first.spec.stage = Some(1);
        let mut second = planned("b", &["a"]);
        second.spec.stage = Some(2);
        assert!(validate(&[first, second]).is_ok());
    }

    #[test]
    fn failed_dependencies_block() {
        let tasks = vec![
            task("a", TaskStatus::Failed, &["a"], &[]),
            task("b", TaskStatus::Pending, &["b"], &["a"]),
            task("c", TaskStatus::Pending, &["c"], &[]),
        ];
        let blocked: Vec<_> = blocked_tasks(&tasks)
            .iter()
            .map(|t| t.key.clone())
            .collect();
        assert_eq!(blocked, ["b"]);
    }
}
