//! Wealthfolio Core - Domain entities, services, and traits.
//!
//! This crate contains the core business logic for Wealthfolio.
//! It is database-agnostic and defines traits that are implemented
//! by the `storage-sqlite` crate.

pub mod accounts;
pub mod activities;
pub mod addons;
pub mod assets;
pub mod constants;
pub mod dca;
pub mod errors;
pub mod events;
pub mod fx;
pub mod goals;
pub mod health;
pub mod limits;
pub mod portfolio;
pub mod private_debt;
pub mod quotes;
pub mod revolut;
pub mod secrets;
pub mod settings;
pub mod snaptrade;
pub mod sync;
pub mod taxonomies;
pub mod users;
pub mod utils;

// Re-export common types from asset and portfolio modules
pub use assets::*;
pub use portfolio::*;

// Re-export error types
pub use errors::Error;
pub use errors::Result;
