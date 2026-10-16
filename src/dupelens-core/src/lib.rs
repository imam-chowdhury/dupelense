//! DupeLens scan engine: exact + similar image duplicate detection, independent of any UI.

pub mod actions;
pub mod audio;
pub mod error;
pub mod doctext;
pub mod docsim;
pub mod dupfolders;
pub mod hashing;
pub mod heic;
pub mod holding;
pub mod identity;
pub mod imaging;
pub mod import;
pub mod kinds;
pub mod license;
pub mod photo;
pub mod quota;
pub mod scan;
pub mod select;
pub mod similar;
pub mod storage;
pub mod store;
pub mod thumbs;
pub mod tidy;
pub mod types;
pub mod video;
pub mod walk;

pub use error::{Error, Result};
pub use types::*;
