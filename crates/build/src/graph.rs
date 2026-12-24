//! The action graph and its ready-queue scheduler.
//!
//! Nodes are keyed by their content digest. Edges express ordering only: the
//! key already commits to every input digest and hashed environment value, so a
//! dependency cannot change without changing the dependent key. The scheduler
//! dispatches ready nodes in a deterministic order while honoring per-class
//! limits, the requested job ceiling, and the memory budget. It starts a worker
//! only when a slot is available, so no thread waits blocked on a resource lock.
//! Results and failures are reported in deterministic action order.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, mpsc};

use seal_cas::{ActionCache, ActionRecord, Digest};
use seal_resources::{ResourceBudget, Role};

use crate::action::Action;
use crate::context::ActionContext;
use crate::error::{BuildError, BuildResult};

#[derive(Clone)]
struct Node {
    action: Action,
    dependencies: Vec<Digest>,
}

/// One node reduced to what the scheduler needs to know.
#[derive(Clone, Debug)]
struct ScheduledTask {
    key: Digest,
    dependencies: Vec<Digest>,
    role: Role,
    kind: String,
    label: String,
    command: Vec<String>,
}

/// A directed acyclic graph of actions.
#[derive(Default)]
pub(crate) struct ActionGraph {
    nodes: BTreeMap<Digest, Node>,
}

impl ActionGraph {
    /// Creates an empty graph.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Adds an action and returns its key.
    ///
    /// Every dependency must already be in the graph.
    pub(crate) fn add(
        &mut self,
        action: Action,
        mut dependencies: Vec<Digest>,
    ) -> BuildResult<Digest> {
        dependencies.sort();
        dependencies.dedup();
        for dependency in &dependencies {
            if !self.nodes.contains_key(dependency) {
                return Err(BuildError::action(format!(
                    "the action `{}` depends on the unknown key `{dependency}`",
                    action.label()
                )));
            }
        }
        let mut command = action.command();
        command.extend(dependencies.iter().map(|key| format!("dep:{key}")));
        let key = ActionCache::key(
            action.kind(),
            action.inputs(),
            &action.environment(),
            &command,
        );
        if let Some(existing) = self.nodes.get(&key) {
            if existing.action.label() != action.label() {
                return Err(BuildError::action(format!(
                    "the actions `{}` and `{}` have the same content key `{key}`",
                    existing.action.label(),
                    action.label()
                )));
            }
            return Ok(key);
        }
        self.nodes.insert(
            key,
            Node {
                action,
                dependencies,
            },
        );
        Ok(key)
    }

    /// Returns the number of nodes.
    #[allow(dead_code)]
    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Returns whether the graph is empty.
    #[allow(dead_code)]
    pub(crate) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Executes every node and returns the records keyed by action key.
    pub(crate) fn execute(
        &self,
        context: &Arc<ActionContext>,
        requested_jobs: usize,
    ) -> BuildResult<BTreeMap<Digest, ActionRecord>> {
        let tasks: BTreeMap<Digest, ScheduledTask> = self
            .nodes
            .iter()
            .map(|(key, node)| {
                let action = &node.action;
                let task = ScheduledTask {
                    key: *key,
                    dependencies: node.dependencies.clone(),
                    role: action.role(),
                    kind: action.kind().to_owned(),
                    label: action.label().to_owned(),
                    command: action.command(),
                };
                (*key, task)
            })
            .collect();
        execute_scheduled(tasks, context.budget, requested_jobs, |key| {
            let node = self
                .nodes
                .get(&key)
                .ok_or_else(|| BuildError::action(format!("unknown action key `{key}`")))?;
            context.run(key, &node.action)
        })
    }
}

fn compare_tasks(
    tasks: &BTreeMap<Digest, ScheduledTask>,
    left: &Digest,
    right: &Digest,
) -> Ordering {
    let left = &tasks[left];
    let right = &tasks[right];
    left.kind
        .cmp(&right.kind)
        .then_with(|| left.label.cmp(&right.label))
        .then_with(|| left.command.cmp(&right.command))
        .then_with(|| left.key.cmp(&right.key))
}

fn sort_ready(ready: &mut [Digest], tasks: &BTreeMap<Digest, ScheduledTask>) {
    ready.sort_by(|left, right| compare_tasks(tasks, left, right));
}

/// Runs the ready-queue scheduler over a prepared task set.
fn execute_scheduled<F>(
    tasks: BTreeMap<Digest, ScheduledTask>,
    budget: ResourceBudget,
    requested_jobs: usize,
    run: F,
) -> BuildResult<BTreeMap<Digest, ActionRecord>>
where
    F: Fn(Digest) -> BuildResult<ActionRecord> + Sync,
{
    let requested_jobs = requested_jobs.max(1);
    let budget_bytes = budget.memory_bytes();
    let mut pending: BTreeMap<Digest, usize> = tasks
        .iter()
        .map(|(key, task)| (*key, task.dependencies.len()))
        .collect();
    let mut dependents: BTreeMap<Digest, Vec<Digest>> = BTreeMap::new();
    for (key, task) in &tasks {
        for dependency in &task.dependencies {
            dependents.entry(*dependency).or_default().push(*key);
        }
    }
    let mut ready: Vec<Digest> = pending
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(key, _)| *key)
        .collect();
    sort_ready(&mut ready, &tasks);
    let mut results = BTreeMap::new();
    let mut failed: Vec<(Digest, BuildError)> = Vec::new();
    let mut active_by_role: HashMap<Role, usize> = HashMap::new();
    let mut active_total = 0usize;
    let mut active_bytes = 0u64;
    let mut stop = false;
    let mut disconnect_error = None;
    let (sender, receiver) = mpsc::channel();
    std::thread::scope(|scope| {
        loop {
            while !stop && active_total < requested_jobs {
                let next = ready.iter().enumerate().find_map(|(index, key)| {
                    let role = tasks[key].role;
                    let limit = budget.effective_jobs(requested_jobs, role);
                    let running = active_by_role.get(&role).copied().unwrap_or(0);
                    if running >= limit {
                        return None;
                    }
                    let bytes = role.estimated_bytes();
                    if active_total > 0 && active_bytes.saturating_add(bytes) > budget_bytes {
                        return None;
                    }
                    Some(index)
                });
                let Some(index) = next else {
                    break;
                };
                let key = ready.remove(index);
                let role = tasks[&key].role;
                *active_by_role.entry(role).or_insert(0) += 1;
                active_total += 1;
                active_bytes = active_bytes.saturating_add(role.estimated_bytes());
                let worker_sender = sender.clone();
                let run = &run;
                scope.spawn(move || {
                    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| run(key)))
                        .unwrap_or_else(|_| Err(BuildError::action("an action worker panicked")));
                    let _ = worker_sender.send((key, outcome));
                });
            }
            if active_total == 0 {
                break;
            }
            let (key, outcome) = match receiver.recv() {
                Ok(message) => message,
                Err(_) => {
                    stop = true;
                    disconnect_error = Some(BuildError::action(
                        "an action worker disconnected without a result",
                    ));
                    break;
                }
            };
            let role = tasks[&key].role;
            if let Some(running) = active_by_role.get_mut(&role) {
                *running = running.saturating_sub(1);
                if *running == 0 {
                    active_by_role.remove(&role);
                }
            }
            active_total = active_total.saturating_sub(1);
            active_bytes = active_bytes.saturating_sub(role.estimated_bytes());
            match outcome {
                Ok(record) => {
                    results.insert(key, record);
                    if !stop && let Some(children) = dependents.get(&key) {
                        for child in children {
                            if let Some(remaining) = pending.get_mut(child) {
                                *remaining = remaining.saturating_sub(1);
                                if *remaining == 0 {
                                    ready.push(*child);
                                }
                            }
                        }
                        sort_ready(&mut ready, &tasks);
                    }
                }
                Err(error) => {
                    failed.push((key, error));
                    stop = true;
                }
            }
        }
    });
    if let Some(error) = disconnect_error {
        return Err(error);
    }
    if !failed.is_empty() {
        failed.sort_by(|(left, _), (right, _)| compare_tasks(&tasks, left, right));
        let code = failed[0].1.code();
        let message = failed
            .iter()
            .map(|(_, error)| error.message())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(BuildError::new(code, message));
    }
    if results.len() != tasks.len() {
        return Err(BuildError::action(
            "the action graph contains a dependency cycle",
        ));
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use seal_resources::{BudgetOrigin, Detected, GIB, MIB};

    use super::*;

    fn digest(name: &str) -> Digest {
        Digest::of_bytes(name.as_bytes())
    }

    fn budget(cpus: usize, bytes: u64) -> ResourceBudget {
        ResourceBudget::fixed(
            bytes,
            Detected {
                cpus,
                ..Detected::default()
            },
            BudgetOrigin::Flag,
        )
    }

    fn task(name: &str, role: Role, dependencies: &[&str]) -> (Digest, ScheduledTask) {
        let key = digest(name);
        (
            key,
            ScheduledTask {
                key,
                dependencies: dependencies.iter().map(|name| digest(name)).collect(),
                role,
                kind: role.as_str().to_owned(),
                label: name.to_owned(),
                command: vec!["test".to_owned(), name.to_owned()],
            },
        )
    }

    fn tasks(entries: &[(&str, Role, &[&str])]) -> BTreeMap<Digest, ScheduledTask> {
        entries
            .iter()
            .map(|(name, role, dependencies)| task(name, *role, dependencies))
            .collect()
    }

    fn record() -> ActionRecord {
        ActionRecord::new("test", Vec::new(), Vec::new())
    }

    #[test]
    fn ready_queue_enforces_class_limits_and_global_jobs() {
        let entries: Vec<(String, Role, Vec<&str>)> = (0..4)
            .map(|index| (format!("frontend-{index}"), Role::Frontend, Vec::new()))
            .chain((0..4).map(|index| (format!("link-{index}"), Role::Link, Vec::new())))
            .collect();
        let borrowed: Vec<(&str, Role, &[&str])> = entries
            .iter()
            .map(|(name, role, dependencies)| (name.as_str(), *role, dependencies.as_slice()))
            .collect();
        let tasks = tasks(&borrowed);
        let roles: BTreeMap<Digest, Role> =
            tasks.iter().map(|(key, task)| (*key, task.role)).collect();
        let names: BTreeMap<Digest, String> = tasks
            .iter()
            .map(|(key, task)| (*key, task.label.clone()))
            .collect();
        let frontend_active = AtomicUsize::new(0);
        let link_active = AtomicUsize::new(0);
        let total_active = AtomicUsize::new(0);
        let max_total = AtomicUsize::new(0);
        let max_frontend = AtomicUsize::new(0);
        let max_link = AtomicUsize::new(0);
        let results = execute_scheduled(tasks.clone(), budget(2, 4 * GIB), 4, |key| {
            let role = roles[&key];
            let total = total_active.fetch_add(1, Ordering::SeqCst) + 1;
            max_total.fetch_max(total, Ordering::SeqCst);
            if role == Role::Frontend {
                assert!(
                    !names[&key].starts_with("link-"),
                    "the task role must match its name"
                );
                let active = frontend_active.fetch_add(1, Ordering::SeqCst) + 1;
                max_frontend.fetch_max(active, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(40));
                frontend_active.fetch_sub(1, Ordering::SeqCst);
            } else {
                assert!(
                    names[&key].starts_with("link-"),
                    "the task role must match its name"
                );
                let active = link_active.fetch_add(1, Ordering::SeqCst) + 1;
                max_link.fetch_max(active, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(40));
                link_active.fetch_sub(1, Ordering::SeqCst);
            }
            total_active.fetch_sub(1, Ordering::SeqCst);
            Ok(record())
        })
        .expect("every scheduled action succeeds");
        assert_eq!(results.len(), tasks.len());
        assert_eq!(
            results.keys().copied().collect::<Vec<_>>(),
            tasks.keys().copied().collect::<Vec<_>>(),
            "results are keyed in deterministic digest order"
        );
        assert_eq!(max_frontend.load(Ordering::SeqCst), 2);
        assert_eq!(max_link.load(Ordering::SeqCst), 2);
        assert_eq!(max_total.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn budget_caps_combined_estimated_bytes_across_classes() {
        let tasks = tasks(&[
            ("frontend", Role::Frontend, &[]),
            ("link-a", Role::Link, &[]),
            ("link-b", Role::Link, &[]),
            ("link-c", Role::Link, &[]),
        ]);
        let roles: BTreeMap<Digest, Role> =
            tasks.iter().map(|(key, task)| (*key, task.role)).collect();
        let active_bytes = AtomicUsize::new(0);
        let max_bytes = AtomicUsize::new(0);
        let max_frontend = AtomicUsize::new(0);
        let frontend_active = AtomicUsize::new(0);
        execute_scheduled(tasks, budget(8, 640 * MIB), 8, |key| {
            let role = roles[&key];
            let bytes = usize::try_from(role.estimated_bytes()).expect("bytes fit usize");
            let now = active_bytes.fetch_add(bytes, Ordering::SeqCst) + bytes;
            max_bytes.fetch_max(now, Ordering::SeqCst);
            if role == Role::Frontend {
                let active = frontend_active.fetch_add(1, Ordering::SeqCst) + 1;
                max_frontend.fetch_max(active, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(80));
                frontend_active.fetch_sub(1, Ordering::SeqCst);
            } else {
                std::thread::sleep(Duration::from_millis(30));
            }
            active_bytes.fetch_sub(bytes, Ordering::SeqCst);
            Ok(record())
        })
        .expect("the budgeted actions succeed");
        assert_eq!(
            max_bytes.load(Ordering::SeqCst),
            640 * MIB as usize,
            "one frontend and one link fit exactly in the 640 MiB budget"
        );
        assert_eq!(
            max_frontend.load(Ordering::SeqCst),
            1,
            "the frontend class limit comes from the memory budget"
        );
    }

    #[test]
    fn ready_actions_run_in_deterministic_order_and_dependents_wait() {
        let tasks = tasks(&[
            ("b", Role::Link, &["a"]),
            ("a", Role::Link, &[]),
            ("z", Role::Link, &[]),
            ("c", Role::Link, &["b"]),
        ]);
        let names: BTreeMap<Digest, String> = tasks
            .iter()
            .map(|(key, task)| (*key, task.label.clone()))
            .collect();
        let log = Mutex::new(Vec::new());
        execute_scheduled(tasks, budget(1, 4 * GIB), 1, |key| {
            let name = &names[&key];
            log.lock().expect("log mutex").push(format!("start:{name}"));
            if name == "a" {
                std::thread::sleep(Duration::from_millis(20));
            }
            log.lock().expect("log mutex").push(format!("end:{name}"));
            Ok(record())
        })
        .expect("ordered actions succeed");
        assert_eq!(
            *log.lock().expect("log mutex"),
            vec![
                "start:a", "end:a", "start:b", "end:b", "start:c", "end:c", "start:z", "end:z"
            ]
        );
    }

    #[test]
    fn failure_stops_new_work_and_joins_running_actions() {
        let tasks = tasks(&[
            ("a", Role::Link, &[]),
            ("b", Role::Link, &[]),
            ("c", Role::Link, &[]),
            ("d", Role::Link, &["a"]),
        ]);
        let names: BTreeMap<Digest, String> = tasks
            .iter()
            .map(|(key, task)| (*key, task.label.clone()))
            .collect();
        let started = Mutex::new(Vec::new());
        let a_finished = AtomicBool::new(false);
        let error = execute_scheduled(tasks, budget(2, 4 * GIB), 2, |key| {
            let name = names[&key].as_str();
            started.lock().expect("started mutex").push(name);
            match name {
                "a" => {
                    std::thread::sleep(Duration::from_millis(60));
                    a_finished.store(true, Ordering::SeqCst);
                    Ok(record())
                }
                "b" => Err(BuildError::action("boom b")),
                other => panic!("the scheduler must not start `{other}` after a failure"),
            }
        })
        .expect_err("the failing action surfaces");
        assert_eq!(error.code(), "E8045");
        assert_eq!(error.message(), "boom b");
        assert!(
            a_finished.load(Ordering::SeqCst),
            "the scheduler waits for already running work before returning"
        );
        let started = started.lock().expect("started mutex");
        assert!(started.contains(&"a"));
        assert!(started.contains(&"b"));
        assert!(!started.contains(&"c"));
        assert!(!started.contains(&"d"));
    }

    #[test]
    fn multiple_failures_are_reported_in_action_order() {
        let tasks = tasks(&[
            ("first-fail", Role::Link, &[]),
            ("second-fail", Role::Link, &[]),
        ]);
        let names: BTreeMap<Digest, String> = tasks
            .iter()
            .map(|(key, task)| (*key, task.label.clone()))
            .collect();
        let error = execute_scheduled(tasks, budget(2, 4 * GIB), 2, |key| {
            let name = names[&key].as_str();
            if name == "second-fail" {
                std::thread::sleep(Duration::from_millis(40));
                return Err(BuildError::action("second"));
            }
            Err(BuildError::action("first"))
        })
        .expect_err("both failures surface");
        assert_eq!(error.message(), "first\nsecond");
    }

    #[test]
    fn worker_panic_becomes_an_action_error() {
        let tasks = tasks(&[("panic", Role::Link, &[])]);
        let error = execute_scheduled(tasks, budget(1, 4 * GIB), 1, |_| {
            panic!("worker panic");
        })
        .expect_err("the panic is converted");
        assert_eq!(error.code(), "E8045");
        assert_eq!(error.message(), "an action worker panicked");
    }
}
