//! One site, from the scan to simulated robot programs.
//!
//! [`Twin`] holds the state: the scan, the owner's answers, the jobs, and the
//! programs that passed. The same [`Twin::call`] serves the web app through the API
//! server, the demo in the browser, and Claude through [`mcp`], so all of them see
//! the same checks. Nobody gets past the step where the owner tapes the sizes.

pub mod mcp;
mod store;
mod twin;
mod view;

pub use store::{Store, StoreError};
pub use twin::{Twin, TwinError};
