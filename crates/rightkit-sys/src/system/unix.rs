//! What macOS and Linux share.

use super::{IpNetwork, NetworkData, Pid, Signal};
use std::collections::HashMap;
use std::ffi::{CStr, OsString};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::unix::ffi::OsStringExt;

/// A pid that `kill` reads as exactly one process. 0 is this process group and a value above
/// `i32::MAX` wraps negative (a group, or with -1 every process).
pub(super) fn single_process(pid: Pid) -> Option<libc::pid_t> {
    libc::pid_t::try_from(pid.as_u32()).ok().filter(|p| *p > 0)
}

pub(super) fn send_checked(
    pid: Pid,
    started: u64,
    now: Option<u64>,
    signal: Signal,
) -> Option<bool> {
    let Some(raw) = single_process(pid) else {
        return Some(false);
    };
    if started != 0 && now != Some(started) {
        return Some(false);
    }
    let number = match signal {
        Signal::Kill => libc::SIGKILL,
        Signal::Term => libc::SIGTERM,
    };
    // SAFETY: `raw` is positive, so the signal goes to one process.
    Some(unsafe { libc::kill(raw, number) } == 0)
}

/// # Safety
/// `address` is null or points to a socket address whose length fits its family.
unsafe fn ip_of(address: *const libc::sockaddr) -> Option<IpAddr> {
    if address.is_null() {
        return None;
    }
    // SAFETY: non-null, and the family says which structure this is.
    unsafe {
        match i32::from((*address).sa_family) {
            libc::AF_INET => {
                let v4 = address.cast::<libc::sockaddr_in>().read_unaligned();
                Some(Ipv4Addr::from(v4.sin_addr.s_addr.to_ne_bytes()).into())
            }
            libc::AF_INET6 => {
                let v6 = address.cast::<libc::sockaddr_in6>().read_unaligned();
                Some(Ipv6Addr::from(v6.sin6_addr.s6_addr).into())
            }
            _ => None,
        }
    }
}

fn prefix_of(mask: Option<IpAddr>) -> u8 {
    match mask {
        Some(IpAddr::V4(m)) => u32::from(m).leading_ones() as u8,
        Some(IpAddr::V6(m)) => u128::from(m).leading_ones() as u8,
        None => 0,
    }
}

/// Adds each address to the interface of the same name; interfaces not listed are left out.
pub(super) fn add_addresses(interfaces: &mut HashMap<OsString, NetworkData>) {
    let mut list = std::ptr::null_mut();
    // SAFETY: a valid out-pointer; the list is freed below.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return;
    }
    let mut at = list;
    while !at.is_null() {
        // SAFETY: an entry of the live list; its name is a C string.
        let (entry, name) = unsafe { (&*at, CStr::from_ptr((*at).ifa_name)) };
        at = entry.ifa_next;
        // A Linux address label such as `eth0:1` belongs to `eth0`.
        let name = name.to_bytes();
        let name = match name.iter().rposition(|b| *b == b':') {
            Some(colon) => &name[..colon],
            None => name,
        };
        let Some(data) = interfaces.get_mut(&OsString::from_vec(name.to_vec())) else {
            continue;
        };
        // SAFETY: both are null or socket addresses owned by the list.
        let (addr, mask) = unsafe { (ip_of(entry.ifa_addr), ip_of(entry.ifa_netmask)) };
        if let Some(addr) = addr {
            let network = IpNetwork {
                addr,
                prefix: prefix_of(mask),
            };
            if !data.networks.contains(&network) {
                data.networks.push(network);
            }
        }
    }
    // SAFETY: `list` came from getifaddrs and is freed once.
    unsafe { libc::freeifaddrs(list) };
}
