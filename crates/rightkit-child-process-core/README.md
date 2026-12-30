# rightkit-child-process-core

Process-ownership core of `rightkit-child-process`: spawn with tree ownership, process identity,
containment (job objects, process groups, parent and session ties), cancellation, wait, output
capture, reaping, the process table and the Tokio wrappers (feature `tokio`). Apps depend on
`rightkit-child-process`, which re-exports it; items marked `#[doc(hidden)]` are for that crate only.
