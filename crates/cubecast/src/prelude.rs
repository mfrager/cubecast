//! Convenient re-exports for embedding Cubecast.
//!
//! ```no_run
//! # #[cfg(feature = "application")]
//! # fn run() -> std::result::Result<(), Box<dyn std::error::Error>> {
//! use cubecast::prelude::*;
//!
//! let engine = Cubecast::in_memory()?;
//! let namespaces = engine.service().namespaces();
//! # let _ = namespaces;
//! # Ok(())
//! # }
//! # fn main() {}
//! ```
//!
//! The example compiles only with the default `application` feature, since
//! `Cubecast` and [`ApplicationService`] are part of it. This module only
//! re-exports names; import the specific submodule when you need the rest of
//! an API.

pub use crate::core::command::{Command, CommandResult};
pub use crate::core::config::Config;
pub use crate::core::error::{Error, Result};
pub use crate::core::id::Id;

#[cfg(feature = "application")]
pub use crate::application::ApplicationService;
#[cfg(feature = "application")]
pub use crate::Cubecast;

#[cfg(feature = "storage")]
pub use crate::rdf::{OxigraphStore, RdfFormat};

pub use crate::core::rdf::{OntologyService, RdfStore};
