//! LG webOS TV control for neomaster: Wake-on-LAN ([`wol`]), the SSAP protocol ([`ssap`],
//! sans-IO) and a connection that speaks it ([`client`]), and the policy for using the TV as
//! N.MUSIC's now-playing screen ([`screen`], sans-IO).

pub mod client;
pub mod screen;
pub mod ssap;
pub mod wol;

pub use client::{Pairing, Session};
pub use wol::Mac;
