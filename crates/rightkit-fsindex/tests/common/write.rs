use std::path::Path;

pub fn write(p: &Path, bytes: usize) {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).unwrap();
    }
    // Deterministic, incompressible-ish content so APFS allocates real blocks.
    let mut x = 0x9e3779b97f4a7c15u64;
    let data: Vec<u8> = (0..bytes)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect();
    std::fs::write(p, data).unwrap();
}
