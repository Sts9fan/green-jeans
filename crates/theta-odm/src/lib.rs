//! theta ODM modules as a Green Jeans device: our own plug-in's behaviour,
//! with a simulated module whose timing is fitted to our MM4 logs. The USB
//! protocol is still to port (see [`wire`]).

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod config;
pub mod device;
pub mod module;
pub mod product;
pub mod wire;

pub use device::ThetaDevices;
pub use module::{Module, SimModule, SimSettings};
pub use product::Product;
