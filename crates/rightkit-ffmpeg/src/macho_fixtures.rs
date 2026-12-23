//! Thin and universal Mach-O fixtures for the content-digest and native-catalog tests.
//! The byte layouts are written out here, not read back from the product parser.

use crate::content_digest::CPU_TYPE_ARM64;

const MH_MAGIC_64: u32 = 0xFEED_FACF;
const LC_SEGMENT_64: u32 = 0x19;
const LC_CODE_SIGNATURE: u32 = 0x1D;
const FAT_MAGIC: u32 = 0xCAFE_BABE;
const FAT_MAGIC_64: u32 = 0xCAFE_BABF;

/// A minimal thin arm64 Mach-O: header, one `__TEXT`, `__LINKEDIT`, optional signature.
/// `linkedit_payload` is the (possibly zero-padded) content before the signature.
pub(crate) fn macho(cputype: u32, linkedit_payload: &[u8], signature: Option<&[u8]>) -> Vec<u8> {
    let ncmds = 2 + u32::from(signature.is_some());
    let sizeofcmds: u32 = 72 * 2 + if signature.is_some() { 16 } else { 0 };
    let cmds_end = 32 + sizeofcmds as usize;
    let text_off = 0x1000usize.max(cmds_end);
    let text = [0xAAu8; 64];
    let linkedit_off = text_off + text.len();
    let sig_off = signature.map(|_| {
        let unpadded = linkedit_off + linkedit_payload.len();
        unpadded.div_ceil(16) * 16
    });
    let file_len = match (sig_off, signature) {
        (Some(off), Some(sig)) => off + sig.len(),
        _ => linkedit_off + linkedit_payload.len(),
    };
    let filesize = (file_len - linkedit_off) as u64;
    let page = if cputype == CPU_TYPE_ARM64 {
        0x4000
    } else {
        0x1000
    };
    let vmsize = filesize.div_ceil(page) * page;
    let mut out = Vec::new();
    out.extend_from_slice(&MH_MAGIC_64.to_le_bytes());
    out.extend_from_slice(&cputype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // cpusubtype
    out.extend_from_slice(&2u32.to_le_bytes()); // MH_EXECUTE
    out.extend_from_slice(&ncmds.to_le_bytes());
    out.extend_from_slice(&sizeofcmds.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // flags
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved
    let segment = |name: &[u8], vm: u64, vmsize: u64, off: u64, size: u64| {
        let mut c = Vec::new();
        c.extend_from_slice(&LC_SEGMENT_64.to_le_bytes());
        c.extend_from_slice(&72u32.to_le_bytes());
        let mut n = [0u8; 16];
        n[..name.len()].copy_from_slice(name);
        c.extend_from_slice(&n);
        for v in [vm, vmsize, off, size] {
            c.extend_from_slice(&v.to_le_bytes());
        }
        c.extend_from_slice(&[0u8; 16]); // prot, nsects, flags
        assert_eq!(c.len(), 72);
        c
    };
    out.extend(segment(
        b"__TEXT",
        0,
        0x4000,
        text_off as u64,
        text.len() as u64,
    ));
    out.extend(segment(
        b"__LINKEDIT",
        0x4000,
        vmsize,
        linkedit_off as u64,
        filesize,
    ));
    if let (Some(off), Some(sig)) = (sig_off, signature) {
        out.extend_from_slice(&LC_CODE_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&(off as u32).to_le_bytes());
        out.extend_from_slice(&(sig.len() as u32).to_le_bytes());
    }
    out.resize(text_off, 0);
    out.extend_from_slice(&text);
    out.extend_from_slice(linkedit_payload);
    if let (Some(off), Some(sig)) = (sig_off, signature) {
        out.resize(off, 0);
        out.extend_from_slice(sig);
    }
    assert_eq!(out.len(), file_len);
    out
}

pub(crate) fn fat(slices: &[(u32, &[u8])], wide: bool) -> Vec<u8> {
    let entry = if wide { 32 } else { 20 };
    let mut out = Vec::new();
    out.extend_from_slice(&(if wide { FAT_MAGIC_64 } else { FAT_MAGIC }).to_be_bytes());
    out.extend_from_slice(&(slices.len() as u32).to_be_bytes());
    let mut offset = (8 + entry * slices.len()).div_ceil(0x4000) * 0x4000;
    let mut body = Vec::new();
    for (cputype, slice) in slices {
        out.extend_from_slice(&cputype.to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        if wide {
            out.extend_from_slice(&(offset as u64).to_be_bytes());
            out.extend_from_slice(&(slice.len() as u64).to_be_bytes());
            out.extend_from_slice(&14u32.to_be_bytes());
            out.extend_from_slice(&0u32.to_be_bytes());
        } else {
            out.extend_from_slice(&(offset as u32).to_be_bytes());
            out.extend_from_slice(&(slice.len() as u32).to_be_bytes());
            out.extend_from_slice(&14u32.to_be_bytes());
        }
        body.resize(offset - (8 + entry * slices.len()), 0);
        body.extend_from_slice(slice);
        offset = (offset + slice.len()).div_ceil(0x4000) * 0x4000;
    }
    out.extend_from_slice(&body);
    out
}
