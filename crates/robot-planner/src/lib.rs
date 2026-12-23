//! Works out which robots fit a confirmed factory layout, and why.
//!
//! [`plan::propose`] is the way in. It takes a layout whose sizes the owner has
//! confirmed, a brief and a list of robots, and returns a [`types::Proposal`]
//! in which every choice carries the numbers that decided it.

pub mod automation;
#[cfg(feature = "serde")]
pub mod catalogue;
pub mod cell;
pub mod chargers;
pub mod column_arm;
pub mod concept;
pub mod coverage;
pub mod demo;
pub mod fit;
pub mod fleet;
pub mod kinematics;
pub mod lift_cart;
pub mod physics;
pub mod plan;
pub mod route;
pub mod testdata;
pub mod types;
pub mod urdf;

pub use plan::propose;
