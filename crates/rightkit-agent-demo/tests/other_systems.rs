//! The systems without the demo. `src/lib.rs` compiles to nothing there ("Platform scope"), so what
//! there is to prove is that the crate still builds and links, and brings no demo code.
#![cfg(not(any(target_os = "macos", windows)))]

use rightkit_agent_demo as _;

#[test]
fn a_host_links_the_crate_without_the_demo() {}
