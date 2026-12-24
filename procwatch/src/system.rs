// SPDX-License-Identifier: GPL-3.0-or-later
//! Describes the computer, for the fetch.
//!
//! No program is started and nothing is sent anywhere; even the IP address
//! comes from the routing tables in `/proc`.

use std::net::Ipv4Addr;
use std::path::Path;
use std::{env, fs};

/// Facts about the computer. What cannot be found out is `None`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct System {
    /// The distribution.
    pub os: Option<String>,
    /// The version of Linux.
    pub kernel: Option<String>,
    /// The desktop or window manager.
    pub desktop: Option<String>,
    /// Seconds since the start.
    pub uptime: Option<u64>,
    /// The number of installed packages.
    pub packages: Option<usize>,
    /// The processor.
    pub cpu: Option<String>,
    /// The graphics cards.
    pub gpus: Vec<String>,
    /// Bytes of memory in use, and of all memory.
    pub memory: Option<(u64, u64)>,
    /// The disk that holds `/`.
    pub disk: Option<Disk>,
    /// The address in the local network.
    pub ip: Option<Ipv4Addr>,
}

/// How full a disk is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    /// Where it is mounted.
    pub mount: String,
    /// Bytes in use.
    pub used: u64,
    /// Bytes that can be used in all.
    pub total: u64,
}

impl System {
    /// Finds everything out. Takes a few milliseconds.
    #[must_use]
    pub fn gather() -> Self {
        let read = |path: &str| fs::read_to_string(path).ok();
        Self {
            os: read("/etc/os-release").as_deref().and_then(parse_os),
            kernel: read("/proc/sys/kernel/osrelease").map(|text| text.trim().to_owned()),
            desktop: desktop(),
            uptime: read("/proc/uptime").and_then(|text| text.split('.').next()?.parse().ok()),
            packages: packages(Path::new("/var/lib/pacman/local")),
            cpu: read("/proc/cpuinfo").as_deref().and_then(parse_cpu),
            gpus: gpus(),
            memory: read("/proc/meminfo").as_deref().and_then(parse_memory),
            disk: disk("/"),
            ip: read("/proc/net/route")
                .zip(read("/proc/net/fib_trie"))
                .and_then(|(routes, trie)| parse_ip(&routes, &trie)),
        }
    }
}

fn parse_os(release: &str) -> Option<String> {
    let line = release.lines().find_map(|line| line.strip_prefix("PRETTY_NAME="))?;
    Some(line.trim_matches(['"', '\'']).to_owned())
}

fn desktop() -> Option<String> {
    let name = ["XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION"]
        .iter()
        .find_map(|name| env::var(name).ok().filter(|value| !value.is_empty()))?;
    // Can be a list such as "ubuntu:GNOME", with the best name last.
    let name = name.rsplit(':').next().unwrap_or(&name).to_owned();
    Some(if name == "KDE" { "KDE Plasma".into() } else { name })
}

fn packages(database: &Path) -> Option<usize> {
    let entries = fs::read_dir(database).ok()?.flatten();
    // Besides one directory per package there is a file with a version.
    Some(entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).count())
}

fn parse_cpu(info: &str) -> Option<String> {
    let line = info.lines().find(|line| line.starts_with("model name"))?;
    let name = line.split_once(':')?.1.replace("(R)", "").replace("(TM)", "");
    // The speed on the label says little about today's processors.
    let name = name.split(" @ ").next().unwrap_or_default().replace(" CPU", "");
    Some(name.trim().to_owned())
}

fn parse_memory(info: &str) -> Option<(u64, u64)> {
    let value = |name: &str| {
        let line = info.lines().find_map(|line| line.strip_prefix(name))?;
        Some(line.split_ascii_whitespace().next()?.parse::<u64>().ok()? * 1024)
    };
    let total = value("MemTotal:")?;
    Some((total.saturating_sub(value("MemAvailable:")?), total))
}

fn disk(mount: &str) -> Option<Disk> {
    let stat = rustix::fs::statvfs(mount).ok()?;
    let used = (stat.f_blocks - stat.f_bfree) * stat.f_frsize;
    // Some space is reserved for root. Counted like this, a disk is full when
    // users cannot write to it any more, as in df.
    Some(Disk { mount: mount.to_owned(), used, total: used + stat.f_bavail * stat.f_frsize })
}

/// Names the graphics cards after the list of PCI devices, which comes with
/// systemd on Arch, or after their driver if the list is not there.
fn gpus() -> Vec<String> {
    let entries = fs::read_dir("/sys/class/drm").into_iter().flatten().flatten();
    let mut cards: Vec<_> = entries
        .filter(|entry| {
            // card1 is a card and card1-eDP-1 one of its sockets.
            let name = entry.file_name();
            name.to_str()
                .and_then(|name| name.strip_prefix("card"))
                .is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
        })
        .map(|entry| entry.path().join("device"))
        .collect();
    cards.sort();
    let database = fs::read("/usr/share/hwdata/pci.ids").unwrap_or_default();
    let database = String::from_utf8_lossy(&database);
    cards.iter().filter_map(|card| gpu(card, &database)).collect()
}

fn gpu(card: &Path, database: &str) -> Option<String> {
    let id = |file| {
        let text = fs::read_to_string(card.join(file)).ok()?;
        Some(text.trim().trim_start_matches("0x").to_owned())
    };
    let named = || find_pci(database, &id("vendor")?, &id("device")?);
    let driver = || {
        let link = fs::read_link(card.join("driver")).ok()?;
        Some(link.file_name()?.to_string_lossy().into_owned())
    };
    named().or_else(driver)
}

/// Vendors start a line, and their devices follow with a tab in front.
fn find_pci(database: &str, vendor: &str, device: &str) -> Option<String> {
    let mut lines = database.lines();
    let vendor = lines.find_map(|line| line.strip_prefix(vendor)?.strip_prefix("  "))?;
    let device = lines
        .take_while(|line| line.starts_with(['\t', '#']))
        .find_map(|line| line.strip_prefix('\t')?.strip_prefix(device)?.strip_prefix("  "))?;
    // "TigerLake-LP GT2 [Iris Xe Graphics]": people know the second name.
    let known = |name: &str| {
        let (_, rest) = name.rsplit_once('[')?;
        Some(rest.trim_end_matches(']').to_owned())
    };
    let brand = known(vendor).unwrap_or_else(|| vendor.to_owned());
    let brand = brand.split([' ', '/']).next().unwrap_or_default();
    let device = known(device).unwrap_or_else(|| device.to_owned());
    Some(format!("{brand} {device}"))
}

/// Finds the own address in the network of the default route.
///
/// `fib_trie` has all addresses of this computer but not their interfaces.
/// `route` has the networks of each interface. An address belongs to the
/// interface whose network it is in.
fn parse_ip(routes: &str, trie: &str) -> Option<Ipv4Addr> {
    let hex = |text: &str| Some(u32::from_be(u32::from_str_radix(text, 16).ok()?));
    let rows: Vec<(&str, u32, u32)> = routes
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_ascii_whitespace().collect();
            Some((*fields.first()?, hex(fields.get(1)?)?, hex(fields.get(7)?)?))
        })
        .collect();
    let (interface, ..) = rows.iter().find(|(_, network, mask)| (*network, *mask) == (0, 0))?;
    let lines: Vec<&str> = trie.lines().collect();
    let own = lines
        .windows(2)
        .filter(|pair| pair[1].trim() == "/32 host LOCAL")
        .filter_map(|pair| pair[0].trim().strip_prefix("|-- ")?.parse::<Ipv4Addr>().ok());
    own.into_iter().find(|ip| {
        rows.iter().any(|(name, network, mask)| {
            name == interface && *mask != 0 && u32::from(*ip) & mask == *network
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_files() {
        assert_eq!(parse_os("NAME=x\nPRETTY_NAME=\"Arch Linux\"\n").as_deref(), Some("Arch Linux"));
        assert_eq!(
            parse_cpu("model name\t: 11th Gen Intel(R) Core(TM) i7-1185G7 @ 3.00GHz\n").as_deref(),
            Some("11th Gen Intel Core i7-1185G7")
        );
        assert_eq!(
            parse_memory("MemTotal: 100 kB\nMemFree: 1 kB\nMemAvailable: 40 kB\n"),
            Some((60 * 1024, 100 * 1024))
        );
    }

    #[test]
    fn names_a_graphics_card() {
        let database = "1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t73bf  Navi 21 [RX 6800]\n\
            8086  Intel Corporation\n\t9a49  TigerLake-LP GT2 [Iris Xe Graphics]\n\t\t103c 880d  X\n";
        let find = |vendor, device| find_pci(database, vendor, device);
        assert_eq!(find("8086", "9a49").as_deref(), Some("Intel Iris Xe Graphics"));
        assert_eq!(find("1002", "73bf").as_deref(), Some("AMD RX 6800"));
        // A device of the next vendor does not count.
        assert_eq!(find("1002", "9a49"), None);
    }

    #[test]
    fn finds_the_address_of_the_default_route() {
        let routes = "Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n\
            docker0 000011AC 00000000 0001 0 0 0 0000FFFF 0 0 0\n\
            wlan0 00000000 0101A8C0 0003 0 0 600 00000000 0 0 0\n\
            wlan0 0001A8C0 00000000 0001 0 0 600 00FFFFFF 0 0 0\n";
        let trie = "Main:\n  +-- 0.0.0.0/0 3 0 5\n     |-- 172.17.0.1\n        /32 host LOCAL\n\
                 |-- 192.168.1.23\n        /32 host LOCAL\n     |-- 192.168.1.255\n        /32 link BROADCAST\n";
        assert_eq!(parse_ip(routes, trie), Some(Ipv4Addr::new(192, 168, 1, 23)));
        assert_eq!(parse_ip("Iface\n", trie), None);
    }

    #[test]
    fn this_computer_has_a_kernel_memory_and_a_disk() {
        let system = System::gather();
        assert!(system.kernel.is_some() && system.uptime.is_some() && system.cpu.is_some());
        assert!(system.memory.is_some_and(|(used, total)| 0 < used && used < total));
        assert!(system.disk.is_some_and(|disk| disk.used <= disk.total));
    }
}
