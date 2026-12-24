// SPDX-License-Identifier: GPL-3.0-or-later
//! Measures the processes below a shell.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::net::{self, Listener};
use crate::process::{Process, tree};

/// What a process, or several together, use at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Usage {
    /// Percent of one processor core, so 200 means two busy cores.
    pub cpu: f64,
    /// Bytes of memory.
    pub memory: u64,
}

/// A line of the process tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    /// The process.
    pub process: Process,
    /// How deep it is; the shell has 0.
    pub depth: usize,
    /// What it uses, without its children.
    pub usage: Usage,
}

/// The state of a tab at one moment.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Snapshot {
    /// Name of the program in the foreground, and what it uses together with
    /// the programs it started. `None` while only the shell is there.
    pub foreground: Option<(String, Usage)>,
    /// Every process, parents before children.
    pub tree: Vec<Node>,
    /// The ports they listen on.
    pub listeners: Vec<Listener>,
    /// Whether one of them has the rights of root.
    pub root: bool,
}

/// Watches the processes of one tab.
///
/// The kernel only counts processor time, so a percentage needs two
/// measurements. The watcher keeps the last one. The first is all zeros.
#[derive(Debug)]
pub struct Watcher {
    shell: i32,
    /// Ticks per process, by ID and start time.
    last: HashMap<(i32, u64), u64>,
    at: Instant,
}

impl Watcher {
    /// Watches the processes below a shell.
    #[must_use]
    pub fn new(shell: i32) -> Self {
        Self { shell, last: HashMap::new(), at: Instant::now() }
    }

    /// Measures. `foreground` is the process group in the foreground.
    pub fn measure(&mut self, foreground: Option<i32>) -> Snapshot {
        let processes = tree(self.shell);
        let seconds = self.at.elapsed().as_secs_f64().max(0.001);
        self.at = Instant::now();
        let per_second = rustix::param::clock_ticks_per_second() as f64;
        let page_size = rustix::param::page_size() as u64;

        let last = std::mem::take(&mut self.last);
        let mut nodes = Vec::with_capacity(processes.len());
        for (depth, process) in processes {
            let key = (process.pid, process.started);
            let before = last.get(&key).copied().unwrap_or(process.ticks);
            let ticks = process.ticks.saturating_sub(before) as f64;
            let usage = Usage {
                cpu: ticks / per_second / seconds * 100.0,
                memory: process.pages * page_size,
            };
            self.last.insert(key, process.ticks);
            nodes.push(Node { process, depth, usage });
        }
        Snapshot {
            foreground: foreground.and_then(|group| self.foreground(&nodes, group)),
            listeners: net::listeners(nodes.iter().map(|node| node.process.pid)),
            root: nodes.iter().any(|node| node.process.is_root()),
            tree: nodes,
        }
    }

    /// Adds up the foreground group and everything below it: what `npm` starts
    /// is more interesting than `npm` itself, and `sudo` puts its command in
    /// another group.
    fn foreground(&self, nodes: &[Node], group: i32) -> Option<(String, Usage)> {
        let leader = nodes.iter().find(|node| node.process.group == group)?;
        if leader.process.pid == self.shell {
            return None;
        }
        let mut members = HashSet::new();
        let mut total = Usage::default();
        for Node { process, usage, .. } in nodes {
            // Parents come first, so their membership is already known.
            if process.group == group || members.contains(&process.parent) {
                members.insert(process.pid);
                total.cpu += usage.cpu;
                total.memory += usage.memory;
            }
        }
        Some((leader.process.name.clone(), total))
    }
}

/// The process groups to stop in order to pause the group `foreground`: first
/// every shell above it, starting with `shell`, and then the group itself.
///
/// The shells have to stop too. A shell notices that its command has stopped,
/// takes the terminal back and shows a prompt, as after Ctrl+Z. To resume, the
/// groups have to continue in the opposite order, for the same reason.
#[must_use]
pub fn stop_order(shell: i32, foreground: i32) -> Vec<i32> {
    let mut groups = vec![foreground];
    let mut pid = foreground;
    while pid != shell
        && let Some(process) = Process::read(pid)
        && let Some(parent) = Process::read(process.parent)
        && parent.pid > 1
    {
        if groups.last() != Some(&parent.group) {
            groups.push(parent.group);
        }
        pid = parent.pid;
    }
    // Something that does not descend from the shell has no shells to stop.
    if pid != shell {
        groups.truncate(1);
    }
    groups.reverse();
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};
    use std::thread;
    use std::time::Duration;

    /// Kills the process at the end of a test, even a failed one, along with
    /// everything it started. Some of that is in groups of its own.
    struct Running(Child);

    impl Drop for Running {
        fn drop(&mut self) {
            for (_, process) in tree(self.0.id() as i32) {
                if let Some(pid) = rustix::process::Pid::from_raw(process.pid) {
                    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
                }
            }
            let _ = self.0.wait();
        }
    }

    fn run(script: &str) -> (Running, i32) {
        let child = Command::new("sh").args(["-c", script]).process_group(0).spawn();
        let child = child.expect("sh starts");
        let pid = child.id() as i32;
        (Running(child), pid)
    }

    #[test]
    fn measures_a_busy_child_and_lists_the_tree() {
        // The `:` keeps sh from replacing itself with the last command.
        let (_running, shell) = run("(while :; do :; done) & sleep 60; :");
        let mut watcher = Watcher::new(shell);
        thread::sleep(Duration::from_millis(100));
        watcher.measure(None);
        thread::sleep(Duration::from_millis(400));
        let snapshot = watcher.measure(None);

        let depths: Vec<_> = snapshot.tree.iter().map(|node| node.depth).collect();
        assert_eq!(depths, [0, 1, 1], "{:?}", snapshot.tree);
        assert!(snapshot.tree.iter().any(|node| node.process.name == "sleep"));
        // Low, because other tests may take the processor away.
        assert!(snapshot.tree[1].usage.cpu > 20.0, "{:?}", snapshot.tree);
        assert!(snapshot.tree[0].usage.memory > 100_000);
        assert!(!snapshot.root);
    }

    #[test]
    fn the_foreground_includes_its_children_but_not_the_shell() {
        let node = |pid, parent, group, cpu| Node {
            process: Process {
                pid,
                parent,
                group,
                name: format!("p{pid}"),
                stopped: false,
                ticks: 0,
                started: 0,
                pages: 0,
            },
            depth: 0,
            usage: Usage { cpu, memory: 10 },
        };
        let watcher = Watcher::new(1);
        // 2 leads the foreground; 3 is in its group, 4 has left it, 5 is a
        // job in the background.
        let nodes =
            [node(1, 0, 1, 1.0), node(2, 1, 2, 2.0), node(3, 2, 2, 4.0), node(4, 3, 4, 8.0)];
        let nodes = [&nodes[..], &[node(5, 1, 5, 16.0)]].concat();
        let total = Usage { cpu: 14.0, memory: 30 };
        assert_eq!(watcher.foreground(&nodes, 2), Some(("p2".into(), total)));
        assert_eq!(watcher.foreground(&nodes, 1), None);
        assert_eq!(watcher.foreground(&nodes, 99), None);
    }

    #[test]
    fn pausing_starts_with_the_shell() {
        let (_running, shell) = run("setsid -w sleep 60; :");
        let mut order = Vec::new();
        for _ in 0..100 {
            thread::sleep(Duration::from_millis(10));
            let tree = tree(shell);
            if let Some((_, sleep)) = tree.iter().find(|(_, process)| process.name == "sleep") {
                order = stop_order(shell, sleep.group);
                assert_eq!(order, [shell, sleep.group]);
                break;
            }
        }
        assert!(!order.is_empty(), "sleep did not start");
        assert_eq!(stop_order(shell, shell), [shell]);
    }
}
