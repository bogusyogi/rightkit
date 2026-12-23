//! A minimal classic-BPF evaluator over `seccomp_data`, for the program tests.
use crate::seccomp::SockFilter;

// Written out here, not taken from the program builder, so a wrong opcode there shows.
const LD_W_ABS: u16 = 0x20;
const JMP_JEQ_K: u16 = 0x15;
const JMP_JGE_K: u16 = 0x35;
const RET_K: u16 = 0x06;
// `struct seccomp_data`: nr, arch, instruction pointer, args.
const DATA_NR: u32 = 0;
const DATA_ARCH: u32 = 4;
const DATA_ARG0_LOW: u32 = 16;

/// Run `prog` for a syscall `nr` made under `arch` with first argument `arg0`.
pub(crate) fn run(prog: &[SockFilter], arch: u32, nr: u32, arg0: u64) -> u32 {
    let mut acc = 0u32;
    let mut pc = 0usize;
    // A classic-BPF program cannot loop; the bound is only a guard against a broken test.
    for _ in 0..prog.len() + 1 {
        let insn = prog[pc];
        pc += 1;
        match insn.code {
            LD_W_ABS => {
                acc = match insn.k {
                    DATA_NR => nr,
                    DATA_ARCH => arch,
                    DATA_ARG0_LOW => arg0 as u32,
                    other => panic!("filter reads unexpected seccomp_data offset {other}"),
                };
            }
            JMP_JEQ_K => {
                pc += usize::from(if acc == insn.k { insn.jt } else { insn.jf });
            }
            JMP_JGE_K => {
                pc += usize::from(if acc >= insn.k { insn.jt } else { insn.jf });
            }
            RET_K => return insn.k,
            other => panic!("unsupported BPF opcode {other:#x}"),
        }
        assert!(pc < prog.len(), "jump past the end of the program");
    }
    panic!("program did not terminate");
}
