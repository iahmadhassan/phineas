//! A local page for exploring a scan in 3D and 2D.
//!
//! [`Scan`] reads and checks a scan folder. [`Server`] serves the page and that one scan
//! on 127.0.0.1. The page itself is in `page/`, built from the TypeScript in `web/`, and
//! is part of this library, so nobody needs Node or a network to use it.

mod chosen;
mod error;
mod scan;
mod server;

pub use error::{Error, Result};
pub use scan::Scan;
pub use server::Server;
