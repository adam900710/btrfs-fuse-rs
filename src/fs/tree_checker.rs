//! Checking tree blocks, see `__btrfs_check_leaf()` and `__btrfs_check_node()`.

use crate::disk::block::{self, View};
use crate::disk::consts::{header_flag, limits, objectid};
use crate::disk::{Header, Item, Key, KeyPtr};
use crate::fs::Fs;

fn check_leaf(fs: &Fs, header: &Header, items: &[Item]) -> std::result::Result<(), String> {
    let data_size = fs.nodesize.saturating_sub(size_of::<Header>() as u32);

    if items.is_empty() {
        if header.flags.get() & header_flag::RELOC == 0 {
            let owner = header.owner.get();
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

        // The per-item checks (check_leaf_item in C) are added with the
        // code that uses each item.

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
        View::Leaf { items, .. } => check_leaf(fs, header, items),
        View::Node { ptrs, .. } => check_node(fs, header, ptrs),
    }
}
