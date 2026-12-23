//! Camera scan of a factory floor: metric layout, sizes with uncertainty, and the
//! step where the owner confirms them.
//!
//! The order is: depth views -> [`extract::reconstruct`] -> [`session::ScanSession`]
//! -> [`session::ConfirmedLayout`]. Nothing downstream accepts a layout whose scale
//! the owner has not checked with a tape. A single fixed camera without depth goes
//! through [`metrology`] instead, and photos that the owner marks by hand go through
//! [`marks`]. That is the way that works with an ordinary camera today.
//!
//! What it can't do: the hall must be rectangular, doors must stand open to be found,
//! things that touch come out as one, anything under 15 cm high is taken for floor,
//! and depth that is off by more than about one percent over whole regions breaks the
//! map. It has been scored on simulated scenes only, never in a real factory.

pub mod camera;
pub mod depth;
pub mod extract;
mod footprint;
pub mod layout;
pub mod marks;
pub mod math;
pub mod measure;
pub mod metrology;
#[cfg(feature = "serde")]
mod packed;
pub mod scene;
pub mod session;
mod surface;
pub mod types;
