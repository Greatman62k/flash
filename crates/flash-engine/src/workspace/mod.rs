//! Workspace scanning and stable capture.

pub mod capture;
pub mod scan;

pub use capture::{capture_file, capture_symlink};
pub use scan::{ScanPolicy, ScannedEntry, scan_workspace};
