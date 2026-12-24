//! The notch drawing core: geometry ([`layout`]), motion ([`motion`]), the hover card model
//! (`card`), the views of its cells (`cells`), its accessibility tree (`access`), the software renderer (`render`), the card swell (`swell`), the card glide (`glide`),
//! the card sequencing (`card_flow`), the card window (`card_window`), the pointer on the docked windows (`interaction`), the docked windows (`dock`), their refresh tick (`tick`), the read-only owner's view (`owner_dock`), the liquid form (`liquid`) and the bound on how much of a string is ever shaped
//! ([`text`]). The renderer and the card model are Windows-only; the application supplies switches, thumbnails and
//! translation through [`host`].

#[cfg(windows)]
pub mod access;
#[cfg(windows)]
pub mod blur;
#[cfg(windows)]
pub mod card;
#[cfg(windows)]
pub mod card_flow;
#[cfg(windows)]
pub mod card_window;
pub mod cells;
#[cfg(windows)]
pub mod dock;
pub mod gauges;
#[cfg(windows)]
pub mod glide;
pub mod host;
#[cfg(windows)]
pub mod interaction;
pub mod layout;
#[cfg(windows)]
pub mod liquid;
#[cfg(windows)]
pub mod monitors;
pub mod motion;
#[cfg(windows)]
pub mod owner_dock;
pub mod panels;
pub mod placement;
pub mod readings;
#[cfg(windows)]
pub mod render;
#[cfg(windows)]
pub mod status_line;
#[cfg(windows)]
pub mod survey;
#[cfg(windows)]
pub mod swell;
pub mod text;
pub mod throttle;
#[cfg(windows)]
pub mod tick;
pub mod wheel;
#[cfg(windows)]
pub mod wheel_face;
#[cfg(windows)]
pub mod wheel_window;
