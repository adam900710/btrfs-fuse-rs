//! Reading a btrfs filesystem, on top of [`crate::disk`].
//!
//! [`Fs::open()`] is what `open_ctree()` is in the C code.

pub mod device;
pub mod error;
pub mod root;
pub mod search;
pub mod superblock;
pub mod tree_block;
pub mod tree_checker;
pub mod volumes;

pub use error::{Error, Result};
pub use root::find_root;
pub use search::{next_item, path_item, prev_item, search_slot, Path, PathEntry};

use std::path::Path as FilePath;

use crate::disk::block::{self, item_data, View};
use crate::disk::consts::{incompat, objectid, super_offset};
use crate::disk::{Key, KeyType, SuperBlock};

use crate::fs::device::{open_device, Device};
use crate::fs::superblock::check_compatibility;
use crate::fs::tree_block::{read_tree_block, Check};
use crate::fs::volumes::{parse_chunk, read_sys_array, ChunkMap};

/// The root of a tree (mirrors C `struct btrfs_root`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Root {
    pub key: Key,
    pub bytenr: u64,
    pub level: u8,
    pub generation: u64,
}

/// An opened filesystem, with its devices, the mapping of the logical
/// addresses, and the superblock.
pub struct Fs {
    pub superblock: Box<SuperBlock>,
    pub devices: Vec<Device>,
    pub chunks: ChunkMap,
    pub sectorsize: u32,
    pub nodesize: u32,
    pub csum_type: u16,
    pub csum_size: usize,
    /// The fsid in the header of the tree blocks, which is the metadata uuid
    /// if the filesystem has one.
    pub metadata_fsid: [u8; 16],
    pub tree_root: Root,
    pub chunk_root: Root,
}

impl Fs {
    /// Open the filesystem of `device`, with the primary superblock of it.
    /// Only that one device is used.
    pub fn open(device: &FilePath) -> Result<Fs> {
        let sb_bytenr = super_offset(0);
        let (first, superblock) = open_device(device, sb_bytenr)?;
        check_compatibility(&superblock)?;
        if superblock.log_root.get() != 0 {
            eprintln!(
                "warning: the log tree is not empty, it is not replayed and recently \
                 fsynced data may be missing"
            );
        }

        let devices = vec![first];

        let sectorsize = superblock.sectorsize.get();
        let csum_type = superblock.csum_type.get();
        let csum_size = crate::disk::csum::info(csum_type).map_or(0, |info| info.size);
        let metadata_fsid = if superblock.incompat_flags.get() & incompat::METADATA_UUID != 0 {
            superblock.metadata_uuid
        } else {
            superblock.fsid
        };
        let mixed = superblock.incompat_flags.get() & incompat::MIXED_GROUPS != 0;

        let chunks = read_sys_array(&superblock, sectorsize, mixed)?;
        let tree_root = Root {
            key: Key {
                objectid: objectid::ROOT_TREE,
                r#type: KeyType::ROOT_ITEM,
                offset: 0,
            },
            bytenr: superblock.root.get(),
            level: superblock.root_level,
            generation: superblock.generation.get(),
        };
        let chunk_root = Root {
            key: Key {
                objectid: objectid::CHUNK_TREE,
                r#type: KeyType::ROOT_ITEM,
                offset: 0,
            },
            bytenr: superblock.chunk_root.get(),
            level: superblock.chunk_root_level,
            generation: superblock.chunk_root_generation.get(),
        };

        let mut fs = Fs {
            nodesize: superblock.nodesize.get(),
            superblock,
            devices,
            chunks,
            sectorsize,
            csum_type,
            csum_size,
            metadata_fsid,
            tree_root,
            chunk_root,
        };
        read_chunk_tree(&mut fs, mixed)?;
        Ok(fs)
    }

    pub fn device(&self, devid: u64) -> Option<&Device> {
        self.devices.iter().find(|device| device.devid == devid)
    }
}

/// Read every chunk item of the tree at `bytenr`, and insert it into `fs.chunks`.
/// For now we do not have a good way to search tree, so here we go through all
/// items in the chunk tree.
fn collect_chunks(fs: &mut Fs, bytenr: u64, check: &Check, mixed: bool) -> Result<()> {
    let buf = read_tree_block(fs, bytenr, check)?;

    let view = match block::parse_block(&buf) {
        Ok(view) => view,
        Err(e) => return Err(Error::Corrupt(format!("bad tree block {bytenr}, {e}"))),
    };
    match view {
        View::Leaf {
            items: leaf_items,
            data,
            ..
        } => {
            for item in leaf_items {
                let key = Key::from(&item.key);
                if key.objectid == objectid::FIRST_CHUNK_TREE && key.r#type == KeyType::CHUNK_ITEM {
                    let data = match item_data(data, item) {
                        Ok(data) => data,
                        Err(e) => {
                            return Err(Error::Corrupt(format!("bad tree block {bytenr}, {e}")));
                        }
                    };
                    let entry = parse_chunk(key.offset, data, fs.sectorsize, mixed)?;
                    fs.chunks.insert(entry);
                }
            }
        }
        View::Node { header, ptrs } => {
            // The level is checked by `read_tree_block()`, so it goes down
            // to the leaves
            for ptr in ptrs {
                let child = Check {
                    level: Some(header.level - 1),
                    generation: Some(ptr.generation.get()),
                };
                collect_chunks(fs, ptr.blockptr.get(), &child, mixed)?;
            }
        }
    }
    Ok(())
}

/// Add the chunks of the chunk tree to the ones of the superblock, see
/// `btrfs_read_chunk_tree()`.
fn read_chunk_tree(fs: &mut Fs, mixed: bool) -> Result<()> {
    let root = fs.chunk_root;
    let check = Check {
        level: Some(root.level),
        generation: Some(root.generation),
    };
    if let Err(e) = collect_chunks(fs, root.bytenr, &check, mixed) {
        return Err(Error::Corrupt(format!("cannot read the chunk tree: {e}")));
    }
    Ok(())
}
