use rightkit_fsindex::Index;
use std::path::{Path, PathBuf};

pub fn dirs_under(idx: &Index, root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    let mut i = 0;
    while i < out.len() {
        let p = out[i].clone();
        for c in idx.children_sorted_by_size(&p).unwrap_or_default() {
            if c.kind == rightkit_fsindex::EntryKind::Dir {
                out.push(c.path);
            }
        }
        i += 1;
    }
    out
}
