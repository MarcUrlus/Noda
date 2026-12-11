//! Legacy module alias retained for source compatibility.
//!
//! The node is named **Channels Manager**; its implementation lives in
//! [`super::channels_manager`]. Old scripts may still refer to `engine::shuffle`,
//! so the public items are re-exported here without duplicating behaviour.

pub use super::channels_manager::*;
