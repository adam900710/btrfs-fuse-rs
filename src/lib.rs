//! Read-only btrfs FUSE server.
//!
//! [`disk`] has the on-disk format, and [`fs`] reads a filesystem.

pub mod disk;
pub mod fs;
pub mod sizes;
