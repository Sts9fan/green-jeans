//! Runs Method Manager 4 methods: flow control and variables in the runner,
//! everything that moves hardware behind the [`Devices`] trait.
//!
//! The rules come from our own methods and run logs; see
//! `notes/runner-semantics.md` in the project folder for the evidence and what
//! still needs checking against MM4.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod error;
pub mod expr;
pub mod program;
pub mod realtime;
pub mod run;
pub mod sim;
pub mod time;
pub mod vars;

pub use error::{RunError, RunResult};
pub use program::Program;
pub use run::{
    Clock, Context, DeviceCall, Devices, Event, EventKind, Host, Outcome, Report, Runner,
};
pub use vars::Variables;
