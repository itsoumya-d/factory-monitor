//! Robot programs that Claude writes and Rust checks.
//!
//! Claude writes a [`types::Plan`] made of a few known steps. [`check`] looks for
//! mistakes, [`sim`] plays a shift with people and other robots in the way, and
//! [`emit`] turns a plan that passed into VDA 5050, a Nav2 behaviour tree or
//! URScript. [`author`] runs the loop between them and writes the briefing.
//!
//! Everything that comes out is a simulated draft. No robot has run it, and a
//! trained person has to check, try and release it.

mod arms;
pub mod author;
mod briefing;
pub mod check;
pub mod context;
mod drive;
pub mod emit;
mod grid;
#[cfg(feature = "serde")]
pub mod json;
mod people;
pub mod sim;
pub mod types;

pub use briefing::briefing;
pub use context::World;
