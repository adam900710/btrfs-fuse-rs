//! Reading and checking the superblock, see `btrfs_read_dev_super()` and
//! `btrfs_check_super()`.

use std::fs::File;
use std::io::ErrorKind;
use std::os::unix::fs::FileExt;
use std::path::Path;

use crate::disk::consts::{incompat, limits, magic, super_flag};
use crate::disk::{csum, SuperBlock};
use zerocopy::{FromZeros, IntoBytes};

use crate::fs::error::{Error, Result};

fn format_csum(csum: &[u8]) -> String {
    let mut s = String::from("0x");
    for byte in csum {
        s.push_str(&format!("{byte:02x}"));
    }
    s
}

/// Read the superblock copy at `bytenr` of a device and check it.
pub fn read_superblock(file: &File, path: &Path, bytenr: u64) -> Result<Box<SuperBlock>> {
    let mut sb = Box::new(SuperBlock::new_zeroed());
    match file.read_exact_at(sb.as_mut_bytes(), bytenr) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => {
            return Err(Error::Corrupt(format!(
                "{}: no superblock at {bytenr}, the device is too small",
                path.display()
            )));
        }
        Err(source) => {
            return Err(Error::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    }

    if let Err(msg) = check_superblock(&sb, bytenr) {
        return Err(Error::Corrupt(format!("{}: {msg}", path.display())));
    }
    Ok(sb)
}

/// `btrfs_check_super()`, and that the superblock is where it says it is.
pub fn check_superblock(sb: &SuperBlock, bytenr: u64) -> std::result::Result<(), String> {
    if sb.bytenr.get() != bytenr {
        return Err(format!(
            "superblock bytenr mismatch, want={bytenr}, have={}",
            sb.bytenr.get()
        ));
    }
    if sb.magic.get() != magic::BTRFS {
        return Err("superblock magic doesn't match".to_string());
    }

    let csum_type = sb.csum_type.get();
    let Some(info) = csum::info(csum_type) else {
        return Err(format!("unsupported checksum algorithm {csum_type}"));
    };
    let Some(found) = csum::compute(csum_type, &sb.as_bytes()[limits::CSUM_SIZE..]) else {
        return Err(format!("unsupported checksum algorithm {csum_type}"));
    };
    if found[..info.size] != sb.csum[..info.size] {
        return Err(format!(
            "superblock checksum mismatch: wanted {} found {}",
            format_csum(&sb.csum[..info.size]),
            format_csum(&found[..info.size])
        ));
    }

    check_sb_members(sb)
}

/// The checks of `btrfs_check_super()` after the checksum.
fn check_sb_members(sb: &SuperBlock) -> std::result::Result<(), String> {
    let sectorsize = sb.sectorsize.get();
    if !sectorsize.is_power_of_two()
        || (sectorsize as usize) < limits::SECTORSIZE_MIN
        || (sectorsize as usize) > limits::SECTORSIZE_MAX
    {
        return Err(format!("invalid sectorsize: {sectorsize}"));
    }
    let nodesize = sb.nodesize.get();
    if nodesize < sectorsize
        || !nodesize.is_multiple_of(sectorsize)
        || (nodesize as usize) > limits::NODESIZE_MAX
    {
        return Err(format!("invalid nodesize: {nodesize}"));
    }
    for (name, bytenr) in [
        ("tree_root", sb.root.get()),
        ("chunk_root", sb.chunk_root.get()),
        ("log_root", sb.log_root.get()),
    ] {
        // Only require the tree block to be aligned to sectorsize.
        // As we can still have unaligned metadata chunks from convert,
        // that is only aligned to sectorsize but not to nodesize.
        if !bytenr.is_multiple_of(u64::from(sectorsize)) {
            return Err(format!("{name} block unaligned: {bytenr}"));
        }
    }
    if sb.bytes_used.get() < 6 * u64::from(nodesize) {
        return Err(format!("invalid bytes_used {}", sb.bytes_used.get()));
    }
    let stripesize = sb.stripesize.get();
    if stripesize != sectorsize {
        return Err(format!("invalid stripesize {stripesize}"));
    }

    let has_metadata_uuid = sb.incompat_flags.get() & incompat::METADATA_UUID != 0;
    if (has_metadata_uuid && sb.dev_item.fsid != sb.metadata_uuid)
        || (!has_metadata_uuid && sb.dev_item.fsid != sb.fsid)
    {
        return Err("dev_item UUID does not match fsid".to_string());
    }
    if sb.num_devices.get() == 0 {
        return Err(format!("invalid num_devices {}", sb.num_devices.get()));
    }

    // It must hold at least one key and one chunk
    let array_size = sb.sys_chunk_array_size.get();
    if (array_size as usize) > limits::SYSTEM_CHUNK_ARRAY_SIZE {
        return Err(format!("invalid system chunk array size {}", array_size));
    }
    let min_array_size = size_of::<crate::disk::DiskKey>() + size_of::<crate::disk::Chunk>();
    if (array_size as usize) < min_array_size {
        return Err(format!(
            "system chunk array too small {array_size} < {min_array_size}"
        ));
    }
    Ok(())
}

/// Incompat features that are refused, with the name used in the error message.
const UNSUPPORTED_INCOMPAT: [(u64, &str); 5] = [
    (incompat::ZONED, "zoned devices"),
    (incompat::EXTENT_TREE_V2, "extent tree v2"),
    (incompat::REMAP_TREE, "remap tree"),
    (incompat::ENCRYPT, "encryption"),
    (incompat::RAID_STRIPE_TREE, "raid stripe tree"),
];

/// Features that this implementation can not deal with, as an error.
pub fn check_compatibility(sb: &SuperBlock) -> Result<()> {
    if sb.flags.get() & super_flag::CHANGING_FSID != 0 {
        return Err(Error::Incompatible(
            "filesystem UUID change in progress".to_string(),
        ));
    }

    for (flag, name) in UNSUPPORTED_INCOMPAT {
        if sb.incompat_flags.get() & flag != 0 {
            return Err(Error::Incompatible(format!("{name} not supported")));
        }
    }

    // Only a single device is used for now.
    if sb.num_devices.get() > 1 {
        return Err(Error::Incompatible(
            "multi-device filesystems not supported".to_string(),
        ));
    }

    let known = incompat::MIXED_BACKREF
        | incompat::DEFAULT_SUBVOL
        | incompat::MIXED_GROUPS
        | incompat::COMPRESS_LZO
        | incompat::COMPRESS_ZSTD
        | incompat::BIG_METADATA
        | incompat::EXTENDED_IREF
        | incompat::RAID56
        | incompat::SKINNY_METADATA
        | incompat::NO_HOLES
        | incompat::METADATA_UUID
        | incompat::RAID1C34
        | incompat::SIMPLE_QUOTA;
    let unknown = sb.incompat_flags.get() & !known;
    if unknown != 0 {
        return Err(Error::Incompatible(format!(
            "incompat features 0x{unknown:x}"
        )));
    }
    Ok(())
}
