//! seccomp-BPF program assembly for the Linux backend.
//!
//! Pure: this builds instruction vectors and never calls into the kernel, so the programs are
//! unit-tested on every host with a small BPF interpreter (see the tests). `linux.rs` loads them.
//!
//! Every program starts by checking `seccomp_data.arch`. A syscall number means different things
//! per architecture, and a 64-bit process can enter the kernel through the 32-bit (`int 0x80`,
//! i386) or x32 (`0x4000_0000 | nr`) tables: without the architecture check a filter written for
//! x86_64 numbers is bypassed by calling the same service under another number. A foreign
//! architecture kills the process (`SECCOMP_RET_KILL_PROCESS`); on x86_64 the x32 range is
//! denied explicitly because it shares `AUDIT_ARCH_X86_64`.
// Both architecture tables are always built (and tested); a given target loads only one.
#![allow(dead_code)]

use std::io;

/// One classic-BPF instruction (`struct sock_filter`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SockFilter {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

const BPF_LD: u16 = 0x00;
const BPF_W: u16 = 0x00;
const BPF_ABS: u16 = 0x20;
const BPF_JMP: u16 = 0x05;
const BPF_JEQ: u16 = 0x10;
const BPF_JGE: u16 = 0x30;
const BPF_K: u16 = 0x00;
const BPF_RET: u16 = 0x06;

pub(crate) const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
pub(crate) const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
const EPERM: u32 = 1;
/// What a denied syscall returns: `EPERM`.
pub(crate) const SECCOMP_RET_DENY: u32 = SECCOMP_RET_ERRNO | EPERM;
/// What a question about extended attributes returns: `EOPNOTSUPP`, as on a disk that has none.
pub(crate) const SECCOMP_RET_UNSUPPORTED: u32 = SECCOMP_RET_ERRNO | 95;

pub(crate) const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
pub(crate) const AUDIT_ARCH_AARCH64: u32 = 0xC000_00B7;

// `struct seccomp_data { int nr; __u32 arch; __u64 instruction_pointer; __u64 args[6]; }`.
const OFFSET_NR: u32 = 0;
const OFFSET_ARCH: u32 = 4;
/// Low 32 bits of `args[0]` (little-endian, as on x86_64 and aarch64). `socket(int domain, ..)`
/// reads only those bits, so the filter must too.
const OFFSET_ARG0_LOW: u32 = 16;
/// x32 ABI syscalls carry this bit on top of the x86_64 architecture value.
const X32_SYSCALL_BIT: u32 = 0x4000_0000;
const AF_UNIX: u32 = 1;

/// Syscall numbers the network-only filter names, per architecture.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NetworkNumbers {
    pub arch: u32,
    pub socket: u32,
    pub socketpair: u32,
    pub io_uring_setup: u32,
    pub io_uring_enter: u32,
    pub io_uring_register: u32,
    /// Deny the whole x32 range (x86_64 only).
    pub deny_x32: bool,
}

/// x86_64 numbers (`arch/x86/entry/syscalls/syscall_64.tbl`).
pub(crate) const X86_64_NETWORK: NetworkNumbers = NetworkNumbers {
    arch: AUDIT_ARCH_X86_64,
    socket: 41,
    socketpair: 53,
    io_uring_setup: 425,
    io_uring_enter: 426,
    io_uring_register: 427,
    deny_x32: true,
};

/// aarch64 numbers (the generic table, `include/uapi/asm-generic/unistd.h`).
pub(crate) const AARCH64_NETWORK: NetworkNumbers = NetworkNumbers {
    arch: AUDIT_ARCH_AARCH64,
    socket: 198,
    socketpair: 199,
    io_uring_setup: 425,
    io_uring_enter: 426,
    io_uring_register: 427,
    deny_x32: false,
};

fn load(offset: u32) -> SockFilter {
    SockFilter {
        code: BPF_LD | BPF_W | BPF_ABS,
        jt: 0,
        jf: 0,
        k: offset,
    }
}

fn jump_eq(k: u32, jt: u8, jf: u8) -> SockFilter {
    SockFilter {
        code: BPF_JMP | BPF_JEQ | BPF_K,
        jt,
        jf,
        k,
    }
}

fn jump_ge(k: u32, jt: u8, jf: u8) -> SockFilter {
    SockFilter {
        code: BPF_JMP | BPF_JGE | BPF_K,
        jt,
        jf,
        k,
    }
}

fn ret(k: u32) -> SockFilter {
    SockFilter {
        code: BPF_RET | BPF_K,
        jt: 0,
        jf: 0,
        k,
    }
}

/// The three instructions that open every program: kill anything not running `arch`, then load
/// the syscall number.
fn arch_prologue(arch: u32) -> [SockFilter; 4] {
    [
        load(OFFSET_ARCH),
        jump_eq(arch, 1, 0),
        ret(SECCOMP_RET_KILL_PROCESS),
        load(OFFSET_NR),
    ]
}

fn jump_offset(from: usize, to: usize) -> io::Result<u8> {
    to.checked_sub(from + 1)
        .and_then(|distance| u8::try_from(distance).ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "seccomp program too long for classic BPF byte jumps",
            )
        })
}

/// x86_64 `getxattr` to `flistxattr` (191 to 196), the calls that read extended attributes, answer
/// "not supported". With `EPERM`, `ls -l` prints an error for every file.
fn no_extended_attributes(arch: u32) -> Vec<SockFilter> {
    if arch != AUDIT_ARCH_X86_64 {
        return Vec::new();
    }
    vec![
        jump_ge(191, 0, 2),
        jump_ge(197, 1, 0),
        ret(SECCOMP_RET_UNSUPPORTED),
    ]
}

/// Default-deny program: only the syscalls in `allowed` return success; everything else returns
/// `EPERM`. `allowed` holds numbers for `arch`; a call made under any other architecture kills
/// the process, and x32 numbers (`nr | 0x4000_0000`) match no entry so they are denied.
pub(crate) fn allowlist_program(arch: u32, allowed: &[u32]) -> io::Result<Vec<SockFilter>> {
    let n = allowed.len();
    let mut prog = Vec::with_capacity(n + 9);
    prog.extend(arch_prologue(arch));
    prog.extend(no_extended_attributes(arch));
    let base = prog.len();
    // The ALLOW instruction is last, right after DENY; each jump skips the compares after it.
    let allow_at = base + n + 1;
    for (i, &nr) in allowed.iter().enumerate() {
        prog.push(jump_eq(nr, jump_offset(base + i, allow_at)?, 0));
    }
    prog.push(ret(SECCOMP_RET_DENY));
    prog.push(ret(SECCOMP_RET_ALLOW));
    Ok(prog)
}

/// Syscall numbers [`local_build_program`] names.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LocalBuildNumbers {
    pub socketpair: u32,
    pub denied: &'static [u32],
}

/// What a confined command may not call on x86_64. Everything else is ordinary work: timers, file
/// times, file watching, polling, scheduling. An allowlist refused those one tool at a time.
///
/// Changing a file outside the granted folders is Landlock's to refuse, not this filter's.
pub(crate) const X86_64_LOCAL_BUILD: LocalBuildNumbers = LocalBuildNumbers {
    socketpair: X86_64_NETWORK.socketpair,
    denied: &[
        // The network: socket, connect, accept, sendto, sendmsg, recvmsg, shutdown, bind, listen,
        // getsockname, getpeername, setsockopt, getsockopt, accept4, recvmmsg, sendmmsg. `recvfrom`
        // only reads a descriptor the process holds.
        41, 42, 43, 44, 46, 47, 48, 49, 50, 51, 52, 54, 55, 288, 299, 307,
        // io_uring makes sockets without `socket`: setup, enter, register.
        425, 426, 427,
        // Other processes: ptrace, process_vm_readv, process_vm_writev, kcmp, pidfd_getfd.
        101, 310, 311, 312, 438,
        // The kernel's key store, whose helpers run outside the sandbox: add_key, request_key, keyctl.
        248, 249, 250,
        // Namespaces and mounts: unshare, setns, mount, umount2, pivot_root, chroot, open_tree,
        // move_mount, fsopen, fsconfig, fsmount, fspick, mount_setattr.
        272, 308, 165, 166, 155, 161, 428, 429, 430, 431, 432, 433, 442,
        // A file by handle, past the path rules: open_by_handle_at.
        304,
        // Kernel surfaces no build needs: bpf, perf_event_open, userfaultfd, fanotify_init,
        // fanotify_mark, syslog.
        321, 298, 323, 300, 301, 103,
        // Extended attributes of files outside the granted folders, which Landlock does not guard:
        // setxattr, lsetxattr, fsetxattr, removexattr, lremovexattr, fremovexattr, setxattrat,
        // removexattrat.
        188, 189, 190, 197, 198, 199, 463, 466,
        // The machine: reboot, swapon, swapoff, sethostname, setdomainname, iopl, ioperm,
        // init_module, delete_module, finit_module, kexec_load, kexec_file_load, settimeofday,
        // clock_settime, adjtimex, clock_adjtime, acct, quotactl, quotactl_fd, vhangup.
        169, 167, 168, 170, 171, 172, 173, 175, 176, 313, 246, 320, 164, 227, 159, 305, 163, 179,
        443, 153,
    ],
};

/// Allows every syscall except `build.denied` and the x32 range, which return `EPERM`; a call made
/// under any other architecture kills the process. `socketpair` is allowed when, and only when, its
/// first argument is `AF_UNIX`.
///
/// `socketpair(AF_UNIX)` makes two sockets connected to each other and to nothing else. Neither has
/// an address, and the calls that could give one an address or another peer stay denied, so the
/// pair carries bytes between the process and its own children only.
pub(crate) fn local_build_program(
    arch: u32,
    build: &LocalBuildNumbers,
) -> io::Result<Vec<SockFilter>> {
    let mut prog: Vec<SockFilter> = arch_prologue(arch).to_vec();
    // After the compares: ALLOW, the domain check, DENY, ALLOW.
    let pair_at = prog.len() + 1 + build.denied.len();
    let check_load_at = pair_at + 2;
    let check_jump_at = check_load_at + 1;
    let deny_at = check_jump_at + 1;
    let allow_at = deny_at + 1;
    prog.push(jump_ge(
        X32_SYSCALL_BIT,
        jump_offset(prog.len(), deny_at)?,
        0,
    ));
    for &nr in build.denied {
        prog.push(jump_eq(nr, jump_offset(prog.len(), deny_at)?, 0));
    }
    prog.push(jump_eq(
        build.socketpair,
        jump_offset(pair_at, check_load_at)?,
        0,
    ));
    prog.push(ret(SECCOMP_RET_ALLOW));
    prog.push(load(OFFSET_ARG0_LOW)); // check_load_at
    prog.push(jump_eq(AF_UNIX, jump_offset(check_jump_at, allow_at)?, 0)); // check_jump_at
    prog.push(ret(SECCOMP_RET_DENY)); // deny_at
    prog.push(ret(SECCOMP_RET_ALLOW)); // allow_at
    Ok(prog)
}

/// Default-allow program that denies only the creation of network endpoints:
///
/// * `socket` and `socketpair` for every domain except `AF_UNIX` (local IPC keeps working);
/// * `io_uring_setup`/`enter`/`register`, which can open and use sockets without a socket
///   syscall;
/// * on x86_64, the whole x32 syscall range, which would otherwise reach `socket` under a number
///   this filter does not name.
///
/// With `deny_unix`, `AF_UNIX` is denied too: every `socket` and `socketpair` returns `EPERM`.
///
/// Anything else is allowed, including `connect` and `sendto`, which need a socket the process
/// can no longer create (an inherited socket descriptor stays the caller's responsibility).
pub(crate) fn network_only_program(
    nr: &NetworkNumbers,
    deny_unix: bool,
) -> io::Result<Vec<SockFilter>> {
    #[derive(Clone, Copy)]
    enum Goto {
        Deny,
        SocketCheck,
    }
    let mut chain: Vec<(SockFilter, Goto)> = Vec::new();
    if nr.deny_x32 {
        // Placeholder jump fields; resolved below once the layout is known.
        chain.push((jump_ge(X32_SYSCALL_BIT, 0, 0), Goto::Deny));
    }
    for number in [nr.io_uring_setup, nr.io_uring_enter, nr.io_uring_register] {
        chain.push((jump_eq(number, 0, 0), Goto::Deny));
    }
    for number in [nr.socket, nr.socketpair] {
        let target = if deny_unix {
            Goto::Deny
        } else {
            Goto::SocketCheck
        };
        chain.push((jump_eq(number, 0, 0), target));
    }

    let mut prog: Vec<SockFilter> = arch_prologue(nr.arch).to_vec();
    let chain_at = prog.len();
    let allow_default_at = chain_at + chain.len();
    let check_load_at = allow_default_at + 1;
    let check_jump_at = check_load_at + 1;
    let deny_at = check_jump_at + 1;
    let allow_at = deny_at + 1;
    for (i, (mut insn, target)) in chain.into_iter().enumerate() {
        let to = match target {
            Goto::Deny => deny_at,
            Goto::SocketCheck => check_load_at,
        };
        insn.jt = jump_offset(chain_at + i, to)?;
        prog.push(insn);
    }
    prog.push(ret(SECCOMP_RET_ALLOW)); // allow_default_at
    prog.push(load(OFFSET_ARG0_LOW)); // check_load_at
    prog.push(jump_eq(AF_UNIX, jump_offset(check_jump_at, allow_at)?, 0)); // check_jump_at
    prog.push(ret(SECCOMP_RET_DENY)); // deny_at
    prog.push(ret(SECCOMP_RET_ALLOW)); // allow_at
    Ok(prog)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seccomp_interpreter::run;

    const I386: u32 = 0x4000_0003;
    const ARM: u32 = 0x4000_0028;

    fn net(prog: &[SockFilter], arch: u32, nr: u32, arg0: u64) -> u32 {
        run(prog, arch, nr, arg0)
    }

    #[test]
    fn allowlist_allows_listed_and_denies_the_rest() {
        let prog = allowlist_program(AUDIT_ARCH_X86_64, &[0, 1, 60]).unwrap();
        for nr in [0, 1, 60] {
            assert_eq!(
                run(&prog, AUDIT_ARCH_X86_64, nr, 0),
                SECCOMP_RET_ALLOW,
                "{nr}"
            );
        }
        for nr in [2, 41, 42, 59, 425] {
            assert_eq!(
                run(&prog, AUDIT_ARCH_X86_64, nr, 0),
                SECCOMP_RET_DENY,
                "{nr}"
            );
        }
    }

    #[test]
    fn extended_attributes_can_be_read_in_a_build_and_never_written() {
        let strict = allowlist_program(AUDIT_ARCH_X86_64, &[0, 1, 60]).unwrap();
        let build = local_build();
        for nr in 191..=196 {
            assert_eq!(
                net(&strict, AUDIT_ARCH_X86_64, nr, 0),
                SECCOMP_RET_UNSUPPORTED
            );
            assert_eq!(net(&build, AUDIT_ARCH_X86_64, nr, 0), SECCOMP_RET_ALLOW);
        }
        for prog in [strict, build] {
            for nr in [188, 189, 190, 197, 198, 199, 463, 466] {
                assert_eq!(
                    net(&prog, AUDIT_ARCH_X86_64, nr, 0),
                    SECCOMP_RET_DENY,
                    "{nr}"
                );
            }
            assert_eq!(net(&prog, AUDIT_ARCH_X86_64, 60, 0), SECCOMP_RET_ALLOW);
        }
    }

    #[test]
    fn allowlist_kills_a_foreign_architecture_even_for_a_listed_number() {
        let prog = allowlist_program(AUDIT_ARCH_X86_64, &[0, 1, 60]).unwrap();
        // i386 `exit` is 1: the same number is `write` on x86_64. Under another architecture it
        // must never reach the allowlist.
        for arch in [I386, ARM, AUDIT_ARCH_AARCH64, 0] {
            assert_eq!(
                run(&prog, arch, 1, 0),
                SECCOMP_RET_KILL_PROCESS,
                "arch {arch:#x}"
            );
        }
    }

    #[test]
    fn allowlist_denies_the_x32_alias_of_an_allowed_number() {
        let prog = allowlist_program(AUDIT_ARCH_X86_64, &[0, 1, 60]).unwrap();
        for nr in [0u32, 1, 60] {
            assert_eq!(
                run(&prog, AUDIT_ARCH_X86_64, nr | X32_SYSCALL_BIT, 0),
                SECCOMP_RET_DENY,
                "{nr}"
            );
        }
    }

    #[test]
    fn allowlist_of_the_whole_real_table_fits_byte_jumps() {
        let all: Vec<u32> = (0..250).collect();
        assert!(allowlist_program(AUDIT_ARCH_X86_64, &all).is_ok());
        // One more than a byte can span: refuse instead of wrapping a jump.
        let too_many: Vec<u32> = (0..300).collect();
        assert!(allowlist_program(AUDIT_ARCH_X86_64, &too_many).is_err());
    }

    fn local_build() -> Vec<SockFilter> {
        local_build_program(AUDIT_ARCH_X86_64, &X86_64_LOCAL_BUILD).unwrap()
    }

    #[test]
    fn local_build_allows_a_unix_socketpair_and_the_listed_calls() {
        let prog = local_build();
        // Among them timer_create, utimensat, getgroups, inotify_init1, sched_setaffinity, prctl.
        for nr in [
            0, 1, 60, 45, 232, 265, 266, 267, 222, 280, 115, 294, 203, 157,
        ] {
            assert_eq!(
                run(&prog, AUDIT_ARCH_X86_64, nr, 0),
                SECCOMP_RET_ALLOW,
                "{nr}"
            );
        }
        // The kernel reads the domain as a 32-bit int: what is above it changes nothing.
        for domain in [1, (0xdead_beef_u64 << 32) | 1] {
            assert_eq!(
                run(&prog, AUDIT_ARCH_X86_64, 53, domain),
                SECCOMP_RET_ALLOW,
                "{domain:#x}"
            );
        }
    }

    #[test]
    fn local_build_denies_every_other_socket_call() {
        let prog = local_build();
        for domain in [
            0u64,
            2,
            3,
            10,
            16,
            17,
            38,
            40,
            44,
            255,
            (0xdead_beef_u64 << 32) | 2,
            1 << 32,
        ] {
            assert_eq!(
                run(&prog, AUDIT_ARCH_X86_64, 53, domain),
                SECCOMP_RET_DENY,
                "socketpair domain {domain:#x}"
            );
        }
        // socket, connect, accept, sendto, sendmsg, recvmsg, bind, listen, accept4, recvmmsg,
        // sendmmsg, io_uring_*, pidfd_getfd: denied even where the first argument reads as AF_UNIX.
        for nr in [
            41, 42, 43, 44, 46, 47, 49, 50, 288, 299, 307, 425, 426, 427, 438,
        ] {
            assert_eq!(
                run(&prog, AUDIT_ARCH_X86_64, nr, 1),
                SECCOMP_RET_DENY,
                "{nr}"
            );
        }
        // Neither under another architecture nor as an x32 number.
        assert_eq!(run(&prog, I386, 53, 1), SECCOMP_RET_KILL_PROCESS);
        assert_eq!(
            run(&prog, AUDIT_ARCH_X86_64, 53 | X32_SYSCALL_BIT, 1),
            SECCOMP_RET_DENY
        );
    }

    #[test]
    fn network_only_allows_ordinary_syscalls() {
        let prog = network_only_program(&X86_64_NETWORK, false).unwrap();
        for nr in [0u32, 1, 2, 3, 59, 60, 231, 257, 332] {
            assert_eq!(
                net(&prog, AUDIT_ARCH_X86_64, nr, 0),
                SECCOMP_RET_ALLOW,
                "{nr}"
            );
        }
    }

    #[test]
    fn network_only_denies_every_non_unix_socket_domain() {
        let prog = network_only_program(&X86_64_NETWORK, false).unwrap();
        // AF_INET, AF_AX25, AF_IPX, AF_APPLETALK, AF_INET6, AF_NETLINK, AF_PACKET, AF_VSOCK,
        // AF_BLUETOOTH, AF_TIPC, AF_ALG, AF_XDP, and out-of-range values.
        for domain in [2u64, 3, 4, 5, 10, 16, 17, 40, 31, 30, 38, 44, 0, 45, 255] {
            for nr in [X86_64_NETWORK.socket, X86_64_NETWORK.socketpair] {
                assert_eq!(
                    net(&prog, AUDIT_ARCH_X86_64, nr, domain),
                    SECCOMP_RET_DENY,
                    "nr {nr} domain {domain}"
                );
            }
        }
    }

    #[test]
    fn network_only_keeps_unix_sockets() {
        let prog = network_only_program(&X86_64_NETWORK, false).unwrap();
        for nr in [X86_64_NETWORK.socket, X86_64_NETWORK.socketpair] {
            assert_eq!(
                net(&prog, AUDIT_ARCH_X86_64, nr, 1),
                SECCOMP_RET_ALLOW,
                "{nr}"
            );
        }
    }

    #[test]
    fn network_only_judges_the_domain_by_its_low_32_bits_like_the_kernel() {
        let prog = network_only_program(&X86_64_NETWORK, false).unwrap();
        // `int domain`: the kernel ignores the upper half of the register. Garbage up there must
        // neither turn AF_INET into AF_UNIX nor AF_UNIX into a denial.
        let garbage = 0xdead_beef_u64 << 32;
        assert_eq!(
            net(&prog, AUDIT_ARCH_X86_64, X86_64_NETWORK.socket, garbage | 2),
            SECCOMP_RET_DENY
        );
        assert_eq!(
            net(&prog, AUDIT_ARCH_X86_64, X86_64_NETWORK.socket, garbage | 1),
            SECCOMP_RET_ALLOW
        );
    }

    #[test]
    fn network_only_denies_io_uring() {
        let prog = network_only_program(&X86_64_NETWORK, false).unwrap();
        for nr in [425u32, 426, 427] {
            assert_eq!(
                net(&prog, AUDIT_ARCH_X86_64, nr, 0),
                SECCOMP_RET_DENY,
                "{nr}"
            );
        }
    }

    #[test]
    fn network_only_kills_a_foreign_architecture() {
        // 32-bit `socketcall` is 102 on i386, and its numbers differ: a filter that skipped the
        // architecture check would let this through as "not socket".
        let prog = network_only_program(&X86_64_NETWORK, false).unwrap();
        for arch in [I386, ARM, AUDIT_ARCH_AARCH64, 0] {
            for nr in [0u32, 41, 102, 359] {
                assert_eq!(
                    net(&prog, arch, nr, 2),
                    SECCOMP_RET_KILL_PROCESS,
                    "arch {arch:#x} nr {nr}"
                );
            }
        }
    }

    #[test]
    fn network_only_denies_the_whole_x32_range() {
        let prog = network_only_program(&X86_64_NETWORK, false).unwrap();
        // x32 `socket` is 0x4000_0029: not 41, so only the range check stops it.
        for nr in [41u32, 0, 1, 425] {
            assert_eq!(
                net(&prog, AUDIT_ARCH_X86_64, nr | X32_SYSCALL_BIT, 2),
                SECCOMP_RET_DENY,
                "x32 {nr}"
            );
        }
        assert_eq!(
            net(&prog, AUDIT_ARCH_X86_64, 0x7fff_ffff, 0),
            SECCOMP_RET_DENY,
            "far above the table"
        );
    }

    #[test]
    fn network_only_on_aarch64_uses_its_own_numbers_and_has_no_x32_rule() {
        let prog = network_only_program(&AARCH64_NETWORK, false).unwrap();
        assert_eq!(net(&prog, AUDIT_ARCH_AARCH64, 198, 2), SECCOMP_RET_DENY);
        assert_eq!(net(&prog, AUDIT_ARCH_AARCH64, 198, 1), SECCOMP_RET_ALLOW);
        assert_eq!(net(&prog, AUDIT_ARCH_AARCH64, 199, 2), SECCOMP_RET_DENY);
        assert_eq!(net(&prog, AUDIT_ARCH_AARCH64, 426, 0), SECCOMP_RET_DENY);
        // x86_64's `socket` number is another syscall here and stays allowed.
        assert_eq!(net(&prog, AUDIT_ARCH_AARCH64, 41, 2), SECCOMP_RET_ALLOW);
        // An x86_64 caller is the wrong architecture for this program.
        assert_eq!(
            net(&prog, AUDIT_ARCH_X86_64, 41, 2),
            SECCOMP_RET_KILL_PROCESS
        );
    }

    #[test]
    fn programs_have_every_jump_inside_and_end_in_a_return() {
        for prog in [
            network_only_program(&X86_64_NETWORK, false).unwrap(),
            network_only_program(&AARCH64_NETWORK, false).unwrap(),
            allowlist_program(AUDIT_ARCH_X86_64, &[0, 1, 2]).unwrap(),
            local_build(),
        ] {
            assert_eq!(prog.last().unwrap().code, BPF_RET | BPF_K);
            for (i, insn) in prog.iter().enumerate() {
                if insn.code & 0x07 == BPF_JMP {
                    assert!(i + 1 + usize::from(insn.jt) < prog.len(), "jt at {i}");
                    assert!(i + 1 + usize::from(insn.jf) < prog.len(), "jf at {i}");
                }
            }
            assert!(prog.len() < 4096, "BPF_MAXINSNS");
        }
    }
}
