//! The resident's own start installs the graph state root: nothing here installs it.

use rightkit_context_runtime::{paths, service};
use rightkit_repo_graph::graph_dir;

#[test]
fn starting_the_resident_keeps_graphs_out_of_the_repository() {
    let repository = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();

    // A test binary is not an installed one, so the start is refused after the root is in place.
    assert!(service::start_resident_engine(service::LifecycleControl::default()).is_err());

    assert!(!graph_dir::set_state_root(other.path().to_path_buf()));
    let graph = graph_dir::graph_dir(repository.path());
    assert!(!graph.starts_with(repository.path()));
    assert!(!graph.starts_with(other.path()));
    assert!(graph.starts_with(paths::state_root()));
}
