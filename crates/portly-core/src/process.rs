use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use sysinfo::{Pid, ProcessesToUpdate, System};

const MAX_PROCESS_TREE_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessAncestor {
    pub pid: u32,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub exe_path: Option<String>,
    pub cmdline: Vec<String>,
    pub cwd: Option<String>,
    pub user: Option<String>,
    pub memory_bytes: u64,
    pub cpu_usage: f32,
    pub parent_pid: Option<u32>,
    pub process_tree: Vec<ProcessAncestor>,
}

/// Normalizes a raw parent PID, treating PID 0 or self-references as `None`.
pub fn normalize_parent_pid(pid: u32, raw_parent: Option<u32>) -> Option<u32> {
    raw_parent.filter(|&ppid| ppid != 0 && ppid != pid)
}

/// Walks parent pointers in a cycle-safe manner and returns the ancestor chain
/// ordered from the root-most ancestor down to the immediate parent.
pub fn build_process_tree<F>(
    pid: u32,
    immediate_parent: Option<u32>,
    mut lookup_parent: F,
) -> Vec<ProcessAncestor>
where
    F: FnMut(u32) -> Option<(Option<u32>, String)>,
{
    let mut visited = HashSet::new();
    visited.insert(pid);

    let mut ancestors = Vec::new();
    let mut current = normalize_parent_pid(pid, immediate_parent);

    while let Some(curr_pid) = current {
        if !visited.insert(curr_pid) || ancestors.len() >= MAX_PROCESS_TREE_DEPTH {
            break;
        }
        let Some((next_parent, name)) = lookup_parent(curr_pid) else {
            break;
        };
        ancestors.push(ProcessAncestor {
            pid: curr_pid,
            name,
        });
        current = normalize_parent_pid(curr_pid, next_parent);
    }

    ancestors.reverse();
    ancestors
}

struct CachedSystem {
    system: System,
    last_refresh: Option<Instant>,
}

static SYS_SAMPLER: OnceLock<Mutex<CachedSystem>> = OnceLock::new();

/// Refreshes a shared `sysinfo::System` snapshot so CPU% deltas and RSS memory
/// are populated both on one-shot CLI invocations and repeated daemon scans.
pub fn with_refreshed_system<R>(f: impl FnOnce(&mut System) -> R) -> R {
    let lock = SYS_SAMPLER.get_or_init(|| {
        Mutex::new(CachedSystem {
            system: System::new(),
            last_refresh: None,
        })
    });

    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let min_interval = sysinfo::MINIMUM_CPU_UPDATE_INTERVAL;

    match guard.last_refresh {
        None => {
            guard.system.refresh_processes(ProcessesToUpdate::All, true);
            if !min_interval.is_zero() {
                std::thread::sleep(min_interval);
                guard.system.refresh_processes(ProcessesToUpdate::All, true);
            }
            guard.last_refresh = Some(Instant::now());
        }
        Some(prev) if prev.elapsed() >= min_interval => {
            guard.system.refresh_processes(ProcessesToUpdate::All, true);
            guard.last_refresh = Some(Instant::now());
        }
        Some(_) => {
            // Keep existing CPU usage delta when called faster than MINIMUM_CPU_UPDATE_INTERVAL.
        }
    }

    f(&mut guard.system)
}

/// Resolves parent PID and cycle-safe ancestor chain from a `sysinfo::System` snapshot.
pub fn build_sysinfo_process_tree(sys: &System, pid: u32) -> (Option<u32>, Vec<ProcessAncestor>) {
    let immediate_parent = sys
        .process(Pid::from_u32(pid))
        .and_then(|p| p.parent())
        .map(|p| p.as_u32());
    let parent_pid = normalize_parent_pid(pid, immediate_parent);
    let tree = build_process_tree(pid, parent_pid, |curr_pid| {
        let proc_ref = sys.process(Pid::from_u32(curr_pid))?;
        let next_parent = proc_ref.parent().map(|p| p.as_u32());
        let name = proc_ref.name().to_string_lossy().to_string();
        Some((next_parent, name))
    });
    (parent_pid, tree)
}
