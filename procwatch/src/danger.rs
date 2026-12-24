// SPDX-License-Identifier: GPL-3.0-or-later
//! Finds programs that should not be interrupted.

use std::fs;
use std::path::{Path, PathBuf};

use crate::process::{Process, tree};

/// Tells what closing a shell would interrupt, such as `pacman is installing
/// packages`, or gives `None` if nothing on the list `guard` runs.
///
/// A name in the list can end in `*`. One with a space means a command of Git.
#[must_use]
pub fn risk(shell: i32, guard: &[String]) -> Option<String> {
    let processes = tree(shell);
    for (_, process) in &processes {
        // Reading the arguments only matters for names on the list.
        let listed = guard.iter().any(|name| matches(name, &process.name));
        if listed {
            return Some(describe(&process.name, &process.arguments()));
        }
        if process.name == "git"
            && guard.iter().any(|name| name == "git rebase")
            && git_command(&process.arguments()).as_deref() == Some("rebase")
        {
            return Some("git rebase is still running".into());
        }
    }
    // A rebase or merge that waits for the user is not a process. Git keeps it
    // as files in the repository.
    let (_, last) = processes.last()?;
    unfinished_git(&working_directory(last)?, guard)
}

fn matches(pattern: &str, name: &str) -> bool {
    // The kernel cuts names off, so the pattern has to be as well.
    match pattern.strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => name == pattern.get(..15).unwrap_or(pattern),
    }
}

fn describe(name: &str, arguments: &[String]) -> String {
    let has = |letter| {
        arguments
            .iter()
            .any(|arg| arg.starts_with('-') && !arg.starts_with("--") && arg.contains(letter))
    };
    let doing = match name {
        "pacman" | "paru" | "yay" if has('R') => "is removing packages",
        "pacman" if !has('S') && !has('U') => "is still running",
        "pacman" | "paru" | "yay" => "is installing packages",
        "dd" => "is copying data",
        "fdisk" | "parted" => "is changing partitions",
        _ if name.starts_with("mkfs") => "is creating a file system",
        _ => "is still running",
    };
    format!("{name} {doing}")
}

/// The command in `git -C somewhere rebase main`.
fn git_command(arguments: &[String]) -> Option<String> {
    let mut rest = arguments.iter().skip(1);
    while let Some(argument) = rest.next() {
        match argument.as_str() {
            // These two are followed by a value.
            "-C" | "-c" => drop(rest.next()),
            option if option.starts_with('-') => {}
            command => return Some(command.to_owned()),
        }
    }
    None
}

fn working_directory(process: &Process) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{}/cwd", process.pid)).ok()
}

fn unfinished_git(dir: &Path, guard: &[String]) -> Option<String> {
    let git = dir.ancestors().find_map(|parent| git_dir(&parent.join(".git")))?;
    let guarded = |command: &str| guard.iter().any(|name| name == command);
    if guarded("git rebase")
        && (git.join("rebase-merge").exists() || git.join("rebase-apply").exists())
    {
        return Some("git rebase is not finished".into());
    }
    if guarded("git merge") && git.join("MERGE_HEAD").exists() {
        return Some("git merge is not finished".into());
    }
    None
}

/// `.git` is a file with the real path in worktrees and submodules.
fn git_dir(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        return Some(path.to_owned());
    }
    let text = fs::read_to_string(path).ok()?;
    Some(path.parent()?.join(text.strip_prefix("gitdir:")?.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn args(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn names_can_have_a_star() {
        assert!(matches("mkfs.*", "mkfs.ext4"));
        assert!(!matches("mkfs.*", "mkfs"));
        assert!(matches("dd", "dd"));
        assert!(!matches("dd", "ddrescue"));
        assert!(matches("a-very-long-program-name", "a-very-long-pro"));
    }

    #[test]
    fn says_what_is_going_on() {
        let say = |line: &str| describe(line.split(' ').next().unwrap_or(""), &args(line));
        assert_eq!(say("pacman -Syu"), "pacman is installing packages");
        assert_eq!(say("pacman -Rns foo"), "pacman is removing packages");
        assert_eq!(say("pacman -Ql foo"), "pacman is still running");
        assert_eq!(say("paru"), "paru is installing packages");
        assert_eq!(say("mkfs.ext4 /dev/sda1"), "mkfs.ext4 is creating a file system");
        assert_eq!(say("make"), "make is still running");
    }

    #[test]
    fn finds_the_command_of_git() {
        let command = |line| git_command(&args(line));
        assert_eq!(command("git -C /tmp -c a=b rebase main").as_deref(), Some("rebase"));
        assert_eq!(command("git commit -m rebase").as_deref(), Some("commit"));
        assert_eq!(command("git"), None);
    }

    #[test]
    fn a_running_program_and_an_unfinished_merge() {
        let dir = std::env::temp_dir().join(format!("extilon-danger-{}", std::process::id()));
        fs::create_dir_all(dir.join(".git")).expect("writable");
        fs::create_dir_all(dir.join("below")).expect("writable");
        let guard = args("sleep").into_iter().chain(["git merge".to_owned()]).collect::<Vec<_>>();
        let mut child = Command::new("sleep")
            .arg("60")
            .current_dir(dir.join("below"))
            .spawn()
            .expect("sleep starts");
        let pid = child.id() as i32;

        assert_eq!(risk(pid, &guard).as_deref(), Some("sleep is still running"));
        assert_eq!(risk(pid, &guard[1..]), None);
        fs::write(dir.join(".git/MERGE_HEAD"), "").expect("writable");
        assert_eq!(risk(pid, &guard[1..]).as_deref(), Some("git merge is not finished"));
        assert_eq!(risk(pid, &[]), None);

        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_dir_all(dir);
    }
}
