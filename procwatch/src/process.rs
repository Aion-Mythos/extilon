// SPDX-License-Identifier: GPL-3.0-or-later
//! Single processes, and the tree below one.

use std::fs;

use serde::{Deserialize, Serialize};

/// What `/proc/<pid>` says about a process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Process {
    /// Its ID.
    pub pid: i32,
    /// The process that started it.
    pub parent: i32,
    /// Its process group. A shell gives every command line one of its own.
    pub group: i32,
    /// The name, which the kernel cuts off after 15 bytes.
    pub name: String,
    /// Whether it is stopped, as by Ctrl+Z.
    pub stopped: bool,
    /// Processor time used so far, in clock ticks.
    pub(crate) ticks: u64,
    /// When it started, in clock ticks since the computer did. Together with
    /// the ID this tells a process from a later one with the same ID.
    pub(crate) started: u64,
    /// Memory in use, in pages.
    pub(crate) pages: u64,
}

impl Process {
    /// Reads a process, or gives `None` if it has ended.
    #[must_use]
    pub fn read(pid: i32) -> Option<Self> {
        Self::parse(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
    }

    /// Parses `/proc/<pid>/stat`; see `man 5 proc_pid_stat`.
    fn parse(stat: &str) -> Option<Self> {
        // The name is in parentheses and can contain some itself, so the last
        // one counts.
        let (pid, rest) = stat.split_once(" (")?;
        let (name, rest) = rest.rsplit_once(") ")?;
        let fields: Vec<&str> = rest.split_ascii_whitespace().collect();
        // The manual counts from 1 and the first field here is its third.
        let number = |field: usize| fields.get(field - 3)?.parse::<u64>().ok();
        Some(Self {
            pid: pid.parse().ok()?,
            parent: fields.get(1)?.parse().ok()?,
            group: fields.get(2)?.parse().ok()?,
            name: name.to_owned(),
            stopped: matches!(*fields.first()?, "T" | "t"),
            ticks: number(14)? + number(15)?,
            started: number(22)?,
            pages: number(24)?,
        })
    }

    /// The command line, split into arguments.
    #[must_use]
    pub fn arguments(&self) -> Vec<String> {
        let bytes = fs::read(format!("/proc/{}/cmdline", self.pid)).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        text.split_terminator('\0').map(str::to_owned).collect()
    }

    /// Whether it has the rights of root right now.
    pub(crate) fn is_root(&self) -> bool {
        let status = fs::read_to_string(format!("/proc/{}/status", self.pid)).unwrap_or_default();
        effective_uid(&status) == Some(0)
    }
}

/// `Uid:` lists the real, effective, saved and file system user.
fn effective_uid(status: &str) -> Option<u32> {
    let line = status.lines().find_map(|line| line.strip_prefix("Uid:"))?;
    line.split_ascii_whitespace().nth(1)?.parse().ok()
}

/// A process and all its descendants, parents before children, with their
/// depth in the tree.
pub(crate) fn tree(root: i32) -> Vec<(usize, Process)> {
    let mut found = Vec::new();
    let mut waiting = vec![(0, root)];
    while let Some((depth, pid)) = waiting.pop() {
        let Some(process) = Process::read(pid) else { continue };
        found.push((depth, process));
        // Reversed, so that the first child is taken from the stack first.
        waiting.extend(children(pid).into_iter().rev().map(|child| (depth + 1, child)));
    }
    found
}

/// The kernel lists children by the thread that started them.
fn children(pid: i32) -> Vec<i32> {
    let threads = fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten().flatten();
    let lists = threads.filter_map(|task| fs::read_to_string(task.path().join("children")).ok());
    let mut pids: Vec<i32> = lists.flat_map(|list| parse_pids(&list).collect::<Vec<_>>()).collect();
    pids.sort_unstable();
    pids
}

fn parse_pids(list: &str) -> impl Iterator<Item = i32> {
    list.split_ascii_whitespace().filter_map(|pid| pid.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_may_contain_spaces_and_parentheses() {
        let stat = "42 (tmux: (1) x) T 7 42 42 0 -1 0 0 0 0 0 30 12 0 0 20 0 1 0 999 4096 25 0";
        let process = Process::parse(stat).expect("a valid line");
        assert_eq!((process.pid, process.parent, process.group), (42, 7, 42));
        assert_eq!(process.name, "tmux: (1) x");
        assert_eq!((process.ticks, process.started, process.pages), (42, 999, 25));
        assert!(process.stopped);
        assert_eq!(Process::parse("42 (short) S 1"), None);
    }

    #[test]
    fn the_effective_user_is_the_second_one() {
        assert_eq!(effective_uid("Name:\tsudo\nUid:\t1000\t0\t0\t0\n"), Some(0));
        assert_eq!(effective_uid("Uid:\t0\t1000\t0\t0\n"), Some(1000));
        assert_eq!(effective_uid(""), None);
    }
}
