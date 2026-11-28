//! Readers for Method Manager 4 files: methods (`.met`) and workspace
//! configuration.
//!
//! The formats were worked out from our own workspaces, not from MM4's code.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod catalog;
pub mod compat;
pub mod edit;
pub mod error;
pub mod instrument;
pub mod method;
pub mod object;
pub mod recipe;
pub mod templates;
pub mod text;
pub mod value;
pub mod workspace;
pub mod write;

pub use error::{Error, Result};
pub use method::{Method, Parameter, Step};
pub use object::Node;
pub use value::Value;
pub use workspace::{Device, Workspace};
