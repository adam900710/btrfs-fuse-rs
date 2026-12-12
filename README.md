# btrfs-fuse-rs

A btrfs FUSE server written in Rust.

**Work in progress.** Nothing is usable yet: there is no FUSE mount, only the
on-disk format definitions and a read-only filesystem reader library. The
near-term goal is a read-only server; read-write support is a long-term goal.

## License

GPL-2.0-only, see [COPYING](COPYING).
