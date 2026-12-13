//! Checking tree blocks, see `__btrfs_check_leaf()` and `__btrfs_check_node()`.

use crate::disk::block::{self, View};
use crate::disk::consts::{file_type, header_flag, limits, objectid, qgroup};
use crate::disk::{hash, items, DirItem, Header, InodeItem, InodeRef, Item, Key, KeyPtr, KeyType};
use crate::fs::Fs;

const S_IFMT: u32 = 0o170000;
const S_IFSOCK: u32 = 0o140000;
const S_IFLNK: u32 = 0o120000;
const S_IFREG: u32 = 0o100000;
const S_IFBLK: u32 = 0o060000;
const S_IFDIR: u32 = 0o040000;
const S_IFCHR: u32 = 0o020000;
const S_IFIFO: u32 = 0o010000;
const S_ISUID: u32 = 0o4000;
const S_ISGID: u32 = 0o2000;
const S_ISVTX: u32 = 0o1000;

/// `btrfs_is_fstree()`: the id of a subvolume. A qgroup id with a level is not one.
fn is_fstree(objectid: u64) -> bool {
    objectid == objectid::FS_TREE
        || (objectid >= objectid::FIRST_FREE && objectid >> qgroup::LEVEL_SHIFT == 0)
}

/// An objectid that can be an inode, in `[FIRST_FREE, LAST_FREE]`.
fn is_inode_objectid(objectid: u64) -> bool {
    (objectid::FIRST_FREE..=objectid::LAST_FREE).contains(&objectid)
}

fn check_ref_name_len(slot: usize, name: &[u8]) -> std::result::Result<(), String> {
    if name.is_empty() || name.len() > limits::NAME_LEN {
        return Err(format!(
            "slot {slot}: invalid name length {}, expect [1, {}]",
            name.len(),
            limits::NAME_LEN
        ));
    }
    Ok(())
}

fn check_prev_ino(
    owner: u64,
    slot: usize,
    key: &Key,
    prev_key: &Key,
) -> std::result::Result<(), String> {
    if slot == 0 || !is_fstree(owner) {
        return Ok(());
    }
    if key.objectid != prev_key.objectid {
        return Err(format!(
            "slot {slot}: previous key objectid mismatch, have {} expect {}",
            key.objectid, prev_key.objectid
        ));
    }
    Ok(())
}

fn check_inode_key(
    owner: u64,
    slot: usize,
    key: &Key,
    item_key_type: KeyType,
) -> std::result::Result<(), String> {
    if item_key_type == KeyType::XATTR_ITEM {
        if key.objectid != 0 || key.r#type != KeyType(0) || key.offset != 0 {
            return Err(format!(
                "slot {slot}: invalid location key for xattr, expect all zero"
            ));
        }
        return Ok(());
    }

    // ROOT_TREE_DIR and FREE_INO are inodes of the root tree. In a subvolume tree the inodes
    // start at FIRST_FREE, which the FUSE nodeids rely on.
    let valid = if is_fstree(owner) {
        is_inode_objectid(key.objectid)
    } else {
        is_inode_objectid(key.objectid)
            || key.objectid == objectid::ROOT_TREE_DIR
            || key.objectid == objectid::FREE_INO
    };
    if !valid {
        return Err(format!(
            "slot {slot}: invalid inode number {}, expect [{}, {}] in a subvolume tree",
            key.objectid,
            objectid::FIRST_FREE,
            objectid::LAST_FREE
        ));
    }

    if key.offset != 0 {
        return Err(format!(
            "slot {slot}: invalid key offset: has {} expect 0",
            key.offset
        ));
    }

    Ok(())
}

fn check_inode_item(
    owner: u64,
    slot: usize,
    key: &Key,
    data: &[u8],
) -> std::result::Result<(), String> {
    check_inode_key(owner, slot, key, KeyType::INODE_ITEM)?;

    if data.len() != size_of::<InodeItem>() {
        return Err(format!(
            "slot {slot}: invalid item size: has {} expect {}",
            data.len(),
            size_of::<InodeItem>()
        ));
    }

    let item = match items::inode_item(data) {
        Ok(item) => item,
        Err(e) => return Err(format!("slot {slot}: {e}")),
    };

    let mode = item.mode.get();
    let valid_mask = S_IFMT | S_ISUID | S_ISGID | S_ISVTX | 0o777;
    if mode & !valid_mask != 0 {
        return Err(format!(
            "slot {slot}: unknown mode bit detected: {:#x}",
            mode & !valid_mask
        ));
    }

    let file_mode = mode & S_IFMT;
    if !matches!(
        file_mode,
        S_IFIFO | S_IFCHR | S_IFDIR | S_IFBLK | S_IFREG | S_IFLNK | S_IFSOCK
    ) {
        return Err(format!(
            "slot {slot}: invalid mode: has {file_mode:#o} expect valid S_IF* bit(s)"
        ));
    }

    if file_mode == S_IFDIR && item.nlink.get() > 1 {
        return Err(format!(
            "slot {slot}: invalid nlink: has {} expect no more than 1 for dir",
            item.nlink.get()
        ));
    }

    // The generation, transid and flags checks of the C code need the
    // superblock, they are added once the checker has it.
    Ok(())
}

fn check_inode_ref(
    owner: u64,
    slot: usize,
    key: &Key,
    prev_key: &Key,
    data: &[u8],
) -> std::result::Result<(), String> {
    check_prev_ino(owner, slot, key, prev_key)?;

    if data.len() <= size_of::<InodeRef>() {
        return Err(format!(
            "slot {slot}: invalid item size, have {} expect > {}",
            data.len(),
            size_of::<InodeRef>()
        ));
    }

    // The offset of the key is the parent directory.
    if is_fstree(owner) && !is_inode_objectid(key.offset) {
        return Err(format!(
            "slot {slot}: invalid offset for ref key, have {}",
            key.offset
        ));
    }

    for res in items::inode_refs(data) {
        let entry = match res {
            Ok(entry) => entry,
            Err(e) => return Err(format!("slot {slot}: {e}")),
        };
        check_ref_name_len(slot, entry.name)?;
    }

    Ok(())
}

fn check_inode_extref(
    owner: u64,
    slot: usize,
    key: &Key,
    prev_key: &Key,
    data: &[u8],
) -> std::result::Result<(), String> {
    check_prev_ino(owner, slot, key, prev_key)?;

    // The kernel accepts an empty item, but one is never written: the item is deleted with
    // its last entry.
    if data.is_empty() {
        return Err(format!("slot {slot}: empty inode extref item"));
    }

    let is_fstree = is_fstree(owner);
    for res in items::inode_extrefs(data) {
        let entry = match res {
            Ok(entry) => entry,
            Err(e) => return Err(format!("slot {slot}: {e}")),
        };
        if is_fstree && !is_inode_objectid(entry.parent) {
            return Err(format!(
                "slot {slot}: invalid parent for extref key, have {}",
                entry.parent
            ));
        }
        check_ref_name_len(slot, entry.name)?;
    }

    Ok(())
}

fn check_dir_item(
    fs: &Fs,
    owner: u64,
    slot: usize,
    key: &Key,
    prev_key: &Key,
    data: &[u8],
) -> std::result::Result<(), String> {
    check_prev_ino(owner, slot, key, prev_key)?;

    // BTRFS_MAX_XATTR_SIZE, the most that a leaf holds in one entry.
    let max_xattr_size = (fs.nodesize as usize)
        .saturating_sub(size_of::<Header>() + size_of::<Item>() + size_of::<DirItem>());

    for res in items::dir_entries(data) {
        let entry = match res {
            Ok(entry) => entry,
            Err(e) => return Err(format!("slot {slot}: {e}")),
        };

        let location = Key::from(&entry.item.location);
        if key.r#type == KeyType::XATTR_ITEM {
            // An xattr has no location, whatever type it claims.
            check_inode_key(owner, slot, &location, key.r#type)?;
        } else if location.r#type == KeyType::ROOT_ITEM {
            if !is_fstree(location.objectid) {
                return Err(format!(
                    "slot {slot}: invalid root location objectid {}",
                    location.objectid
                ));
            }
        } else if location.r#type == KeyType::INODE_ITEM || location.r#type == KeyType(0) {
            check_inode_key(owner, slot, &location, key.r#type)?;
        } else {
            return Err(format!(
                "slot {slot}: invalid location key type {:?}",
                location.r#type
            ));
        }

        let dir_type = entry.item.r#type;
        if dir_type == file_type::UNKNOWN || dir_type >= file_type::MAX {
            return Err(format!("slot {slot}: invalid dir item type {dir_type}"));
        }
        if key.r#type == KeyType::XATTR_ITEM && dir_type != file_type::XATTR {
            return Err(format!(
                "slot {slot}: invalid dir item type for xattr: {dir_type}"
            ));
        }
        if dir_type == file_type::XATTR && key.r#type != KeyType::XATTR_ITEM {
            return Err(format!(
                "slot {slot}: xattr dir type found for non-xattr key"
            ));
        }

        let name_len = usize::from(entry.item.name_len.get());
        let data_len = usize::from(entry.item.data_len.get());
        if name_len > limits::NAME_LEN {
            return Err(format!(
                "slot {slot}: dir item name len too long: {name_len}"
            ));
        }
        let Some(total_name_data) = name_len.checked_add(data_len) else {
            return Err(format!("slot {slot}: name and data len overflow"));
        };
        if total_name_data > max_xattr_size {
            return Err(format!(
                "slot {slot}: dir item name and data len too long, have {total_name_data} \
                 max {max_xattr_size}"
            ));
        }
        if dir_type != file_type::XATTR && data_len != 0 {
            return Err(format!(
                "slot {slot}: dir item with invalid data len {data_len}, expect 0"
            ));
        }

        if (key.r#type == KeyType::DIR_ITEM || key.r#type == KeyType::XATTR_ITEM)
            && hash::name_hash(entry.name) != key.offset
        {
            return Err(format!(
                "slot {slot}: name hash mismatch with key: have {:#x} expect {:#x}",
                hash::name_hash(entry.name),
                key.offset
            ));
        }
    }

    Ok(())
}

fn check_leaf_item(
    fs: &Fs,
    owner: u64,
    slot: usize,
    key: &Key,
    prev_key: &Key,
    data: &[u8],
) -> std::result::Result<(), String> {
    match key.r#type {
        KeyType::INODE_ITEM => check_inode_item(owner, slot, key, data),
        KeyType::INODE_REF => check_inode_ref(owner, slot, key, prev_key, data),
        KeyType::INODE_EXTREF => check_inode_extref(owner, slot, key, prev_key, data),
        KeyType::DIR_ITEM | KeyType::DIR_INDEX | KeyType::XATTR_ITEM => {
            check_dir_item(fs, owner, slot, key, prev_key, data)
        }
        _ => Ok(()),
    }
}

fn check_leaf(
    fs: &Fs,
    header: &Header,
    items: &[Item],
    data: &[u8],
) -> std::result::Result<(), String> {
    let data_size = fs.nodesize.saturating_sub(size_of::<Header>() as u32);

    let owner = header.owner.get();
    if items.is_empty() {
        if header.flags.get() & header_flag::RELOC == 0 {
            if owner == objectid::ROOT_TREE
                || owner == objectid::CHUNK_TREE
                || owner == objectid::DEV_TREE
                || owner == objectid::FS_TREE
                || owner == objectid::DATA_RELOC_TREE
            {
                return Err(format!("invalid root, root {owner} must never be empty"));
            }
            if owner == 0 {
                return Err("invalid owner, root 0 is not defined".to_string());
            }
            if owner == objectid::EXTENT_TREE {
                return Err(format!("invalid root, root {owner} must never be empty"));
            }
        }
        return Ok(());
    }

    let mut prev_key = Key::default();
    for (slot, item) in items.iter().enumerate() {
        let key = Key::from(&item.key);
        if key <= prev_key {
            return Err(format!(
                "slot {slot}: bad key order, prev {prev_key:?} current {key:?}"
            ));
        }

        let offset = item.offset.get();
        let size = item.size.get();
        let Some(item_data_end) = offset.checked_add(size) else {
            return Err(format!(
                "slot {slot}: item offset {offset} and size {size} overflow"
            ));
        };

        let item_end_expected = if slot == 0 {
            data_size
        } else {
            items[slot - 1].offset.get()
        };

        if item_data_end != item_end_expected {
            return Err(format!(
                "slot {slot}: unexpected item end, have {item_data_end} \
                 expect {item_end_expected}"
            ));
        }

        if item_data_end > data_size {
            return Err(format!(
                "slot {slot}: slot end outside of leaf, \
                 have {item_data_end} expect range [0, {data_size}]"
            ));
        }

        // The offset is within the data area here, so this can not overflow.
        let item_end = (size_of::<Header>() + (slot + 1) * size_of::<Item>()) as u32;
        let data_start = size_of::<Header>() as u32 + offset;
        if data_start < item_end {
            return Err(format!(
                "slot {slot} overlaps with its data, \
                 item end {item_end} data start {data_start}"
            ));
        }

        let item_bytes = match block::item_data(data, item) {
            Ok(bytes) => bytes,
            Err(e) => return Err(format!("slot {slot}: {e}")),
        };
        check_leaf_item(fs, owner, slot, &key, &prev_key, item_bytes)?;

        prev_key = key;
    }

    Ok(())
}

fn check_node(fs: &Fs, header: &Header, ptrs: &[KeyPtr]) -> std::result::Result<(), String> {
    let level = usize::from(header.level);
    if !(1..limits::MAX_LEVEL).contains(&level) {
        return Err(format!(
            "invalid level for node, have {level} expect [1, {}]",
            limits::MAX_LEVEL - 1
        ));
    }

    let avail = (fs.nodesize as usize).saturating_sub(size_of::<Header>());
    let node_ptrs_per_block = avail / size_of::<KeyPtr>();
    let nritems = ptrs.len();
    if nritems < 1 || nritems > node_ptrs_per_block {
        return Err(format!(
            "invalid nritems for node, have {nritems} \
             expect [1, {node_ptrs_per_block}]"
        ));
    }

    for (slot, ptr) in ptrs.iter().enumerate() {
        let blockptr = ptr.blockptr.get();
        // Logical address 0 is valid, older filesystems can have a chunk there.
        if !blockptr.is_multiple_of(u64::from(fs.sectorsize)) {
            return Err(format!(
                "slot {slot}: unaligned pointer {blockptr}, \
                 expected alignment {}",
                fs.sectorsize
            ));
        }

        if slot + 1 < nritems {
            let key = Key::from(&ptr.key);
            let next_key = Key::from(&ptrs[slot + 1].key);
            if key >= next_key {
                return Err(format!(
                    "slot {slot}: bad key order, current {key:?} next {next_key:?}"
                ));
            }
        }
    }

    Ok(())
}

/// Check the parts of a tree block that need nothing but the block.
pub fn check_block(fs: &Fs, buf: &[u8]) -> std::result::Result<(), String> {
    let view = match block::parse_block(buf) {
        Ok(view) => view,
        Err(e) => return Err(e.to_string()),
    };
    let header = block::header(&view);

    if header.flags.get() & header_flag::WRITTEN == 0 {
        return Err("header flag WRITTEN is not set".to_string());
    }

    match view {
        View::Leaf { items, data, .. } => check_leaf(fs, header, items, data),
        View::Node { ptrs, .. } => check_node(fs, header, ptrs),
    }
}
