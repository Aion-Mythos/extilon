// SPDX-License-Identifier: GPL-3.0-or-later
//! Which ports the processes of a tab listen on.
//!
//! `/proc/net/tcp` lists every socket with its inode, and `/proc/<pid>/fd` has
//! links such as `socket:[12345]`. The numbers connect the two.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// A place where a program waits for connections.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Listener {
    /// The port.
    pub port: u16,
    /// `localhost`, or the address if it only listens on that one.
    pub host: String,
}

/// The listeners of some processes, without duplicates.
///
/// Programs of other users keep their files secret, so theirs are missing.
pub(crate) fn listeners(pids: impl Iterator<Item = i32>) -> Vec<Listener> {
    let mut sockets = HashMap::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let text = fs::read_to_string(table).unwrap_or_default();
        sockets.extend(text.lines().filter_map(parse_listener));
    }
    if sockets.is_empty() {
        return Vec::new();
    }
    let found: BTreeSet<Listener> =
        pids.flat_map(socket_inodes).filter_map(|inode| sockets.get(&inode).cloned()).collect();
    found.into_iter().collect()
}

fn socket_inodes(pid: i32) -> Vec<u64> {
    let files = fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten();
    let links = files.filter_map(|file| fs::read_link(file.path()).ok());
    links
        .filter_map(|link| link.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok())
        .collect()
}

/// Parses a line of the table into the inode and the listener. Sockets in
/// another state than listening give `None`.
fn parse_listener(line: &str) -> Option<(u64, Listener)> {
    const LISTEN: &str = "0A";
    let fields: Vec<&str> = line.split_ascii_whitespace().collect();
    if *fields.get(3)? != LISTEN {
        return None;
    }
    let (address, port) = fields.get(1)?.split_once(':')?;
    let address = parse_address(address)?;
    let host = match address {
        ip if ip.is_loopback() || ip.is_unspecified() => "localhost".to_owned(),
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => format!("[{ip}]"),
    };
    let port = u16::from_str_radix(port, 16).ok()?;
    Some((fields.get(9)?.parse().ok()?, Listener { port, host }))
}

/// Addresses are printed as numbers of 32 bits in the byte order of the
/// computer, although their bytes are in network order.
fn parse_address(hex: &str) -> Option<IpAddr> {
    let word = |at: usize| Some(u32::from_str_radix(hex.get(at..at + 8)?, 16).ok()?.to_ne_bytes());
    if hex.len() == 8 {
        return Some(Ipv4Addr::from(word(0)?).into());
    }
    let mut bytes = [0; 16];
    for (index, chunk) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *chunk = word(index * 8)?;
    }
    // Programs that serve both kinds see IPv4 addresses inside IPv6 ones.
    Some(Ipv6Addr::from(bytes).to_canonical())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn parse(address: &str, state: &str) -> Option<(u64, Listener)> {
        parse_listener(&format!(
            " 0: {address} 00000000:0000 {state} 00000000:00000000 00:00000000 00000000 1000 0 77 1"
        ))
    }

    #[test]
    fn addresses_are_named() {
        let host = |address| parse(address, "0A").map(|(_, listener)| listener.host);
        assert_eq!(host("0100007F:1435").as_deref(), Some("localhost"));
        assert_eq!(host("00000000:1435").as_deref(), Some("localhost"));
        assert_eq!(host("0501A8C0:0050").as_deref(), Some("192.168.1.5"));
        assert_eq!(host("00000000000000000000000001000000:1435").as_deref(), Some("localhost"));
        assert_eq!(host("B80D0120000000000000000001000000:1435").as_deref(), Some("[2001:db8::1]"));
    }

    #[test]
    fn only_listening_sockets_count() {
        let listener = Listener { port: 5173, host: "localhost".into() };
        assert_eq!(parse("0100007F:1435", "0A"), Some((77, listener)));
        assert_eq!(parse("0100007F:1435", "01"), None);
        assert_eq!(parse_listener("  sl  local_address rem_address   st"), None);
    }

    #[test]
    fn finds_a_real_listener() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            let Ok(socket) = TcpListener::bind(address) else { continue };
            let port = socket.local_addr().expect("bound").port();
            let found = listeners(std::iter::once(std::process::id() as i32));
            assert!(found.contains(&Listener { port, host: "localhost".into() }), "{found:?}");
        }
    }
}
