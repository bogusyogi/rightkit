use crate::dirs_under::dirs_under;
use crate::static_config::static_config;
use crate::wait_settled::wait_settled;
use rightkit_fsindex::Index;
use std::path::Path;

/// Every folder's rollup in `live` must equal a fresh full crawl of the same root.
pub fn assert_matches_fresh_crawl(live: &Index, root: &Path) {
    wait_settled(live);
    let fresh = Index::open(static_config(root)).unwrap();
    let a = dirs_under(live, root);
    let b = dirs_under(&fresh, root);
    assert_eq!(a.len(), b.len(), "folder sets differ");
    for d in a {
        let (x, y) = (
            live.folder_size(&d).unwrap(),
            fresh.folder_size(&d).unwrap(),
        );
        // mtime-independent: compare size fields only
        assert_eq!(
            (x.logical, x.allocated, x.allocated_unique, x.files),
            (y.logical, y.allocated, y.allocated_unique, y.files),
            "rollup mismatch at {}",
            d.display()
        );
    }
}
