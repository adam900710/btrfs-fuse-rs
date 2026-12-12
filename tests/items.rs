//! Integration tests for leaf item parsing across test images.

mod common;

use btrfs_fuse::disk::consts::objectid;
use btrfs_fuse::disk::hash::name_hash;
use btrfs_fuse::disk::items::{dir_entries, inode_extrefs, inode_item, inode_refs};
use btrfs_fuse::disk::{Key, KeyType};
use btrfs_fuse::fs::search::{next_item, path_item, search_slot};
use btrfs_fuse::fs::{find_root, Fs};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn validate_items_in_fs_tree() -> TestResult {
    let images = common::load_images()?;
    let mut failures = Vec::new();
    let mut image_counts = Vec::new();

    for image in &images {
        let fs = match Fs::open(image) {
            Ok(fs) => fs,
            Err(e) => {
                failures.push(format!("{}: failed to open: {e}", image.display()));
                continue;
            }
        };

        let fs_root = match find_root(&fs, objectid::FS_TREE) {
            Ok(Some(root)) => root,
            Ok(None) => {
                failures.push(format!("{}: missing FS_TREE root", image.display()));
                continue;
            }
            Err(e) => {
                failures.push(format!("{}: find_root error: {e}", image.display()));
                continue;
            }
        };

        let start_key = Key {
            objectid: 0x0,
            r#type: KeyType(0x0),
            offset: 0x0,
        };

        let (mut path, _) = match search_slot(&fs, &fs_root, &start_key) {
            Ok(res) => res,
            Err(e) => {
                failures.push(format!("{}: search_slot failed: {e}", image.display()));
                continue;
            }
        };

        let mut inode_count: usize = 0;
        let mut dir_item_count: usize = 0;
        let mut dir_index_count: usize = 0;
        let mut xattr_count: usize = 0;

        loop {
            let item_opt = match path_item(&path) {
                Ok(opt) => opt,
                Err(e) => {
                    failures.push(format!("{}: path_item failed: {e}", image.display()));
                    break;
                }
            };

            let Some((key, data)) = item_opt else {
                break;
            };

            match key.r#type {
                KeyType::INODE_ITEM => match inode_item(data) {
                    Ok(_) => {
                        if key.offset != 0x0 {
                            failures.push(format!(
                                "{}: ({:#x}, {:#x}, {:#x}): INODE_ITEM offset is not 0",
                                image.display(),
                                key.objectid,
                                key.r#type.0,
                                key.offset,
                            ));
                        } else {
                            inode_count += 1;
                        }
                    }
                    Err(e) => {
                        failures.push(format!(
                            "{}: ({:#x}, {:#x}, {:#x}): INODE_ITEM parse error: {e:?}",
                            image.display(),
                            key.objectid,
                            key.r#type.0,
                            key.offset,
                        ));
                    }
                },
                KeyType::INODE_REF => {
                    for ref_res in inode_refs(data) {
                        match ref_res {
                            Ok(entry) => {
                                if entry.name.is_empty() {
                                    failures.push(format!(
                                        "{}: ({:#x}, {:#x}, {:#x}): INODE_REF empty name",
                                        image.display(),
                                        key.objectid,
                                        key.r#type.0,
                                        key.offset,
                                    ));
                                }
                            }
                            Err(e) => {
                                failures.push(format!(
                                    "{}: ({:#x}, {:#x}, {:#x}): INODE_REF parse error: {e:?}",
                                    image.display(),
                                    key.objectid,
                                    key.r#type.0,
                                    key.offset,
                                ));
                            }
                        }
                    }
                }
                KeyType::INODE_EXTREF => {
                    for extref_res in inode_extrefs(data) {
                        match extref_res {
                            Ok(entry) => {
                                if entry.name.is_empty() {
                                    failures.push(format!(
                                        "{}: ({:#x}, {:#x}, {:#x}): INODE_EXTREF empty name",
                                        image.display(),
                                        key.objectid,
                                        key.r#type.0,
                                        key.offset,
                                    ));
                                }
                            }
                            Err(e) => {
                                failures.push(format!(
                                    "{}: ({:#x}, {:#x}, {:#x}): INODE_EXTREF parse error: {e:?}",
                                    image.display(),
                                    key.objectid,
                                    key.r#type.0,
                                    key.offset,
                                ));
                            }
                        }
                    }
                }
                KeyType::DIR_ITEM => {
                    for entry_res in dir_entries(data) {
                        match entry_res {
                            Ok(entry) => {
                                let hash = name_hash(entry.name);
                                if hash != key.offset {
                                    failures.push(format!(
                                        "{}: ({:#x}, {:#x}, {:#x}): DIR_ITEM hash mismatch {:#x}",
                                        image.display(),
                                        key.objectid,
                                        key.r#type.0,
                                        key.offset,
                                        hash,
                                    ));
                                }
                                dir_item_count += 1;
                            }
                            Err(e) => {
                                failures.push(format!(
                                    "{}: ({:#x}, {:#x}, {:#x}): DIR_ITEM parse error: {e:?}",
                                    image.display(),
                                    key.objectid,
                                    key.r#type.0,
                                    key.offset,
                                ));
                            }
                        }
                    }
                }
                KeyType::XATTR_ITEM => {
                    for entry_res in dir_entries(data) {
                        match entry_res {
                            Ok(entry) => {
                                let hash = name_hash(entry.name);
                                if hash != key.offset {
                                    failures.push(format!(
                                        "{}: ({:#x}, {:#x}, {:#x}): XATTR_ITEM hash mismatch {:#x}",
                                        image.display(),
                                        key.objectid,
                                        key.r#type.0,
                                        key.offset,
                                        hash,
                                    ));
                                }
                                xattr_count += 1;
                            }
                            Err(e) => {
                                failures.push(format!(
                                    "{}: ({:#x}, {:#x}, {:#x}): XATTR_ITEM parse error: {e:?}",
                                    image.display(),
                                    key.objectid,
                                    key.r#type.0,
                                    key.offset,
                                ));
                            }
                        }
                    }
                }
                KeyType::DIR_INDEX => {
                    for entry_res in dir_entries(data) {
                        match entry_res {
                            Ok(entry) => {
                                if entry.name.is_empty() {
                                    failures.push(format!(
                                        "{}: ({:#x}, {:#x}, {:#x}): DIR_INDEX empty name",
                                        image.display(),
                                        key.objectid,
                                        key.r#type.0,
                                        key.offset,
                                    ));
                                }
                                dir_index_count += 1;
                            }
                            Err(e) => {
                                failures.push(format!(
                                    "{}: ({:#x}, {:#x}, {:#x}): DIR_INDEX parse error: {e:?}",
                                    image.display(),
                                    key.objectid,
                                    key.r#type.0,
                                    key.offset,
                                ));
                            }
                        }
                    }
                }
                _ => {}
            }

            match next_item(&fs, &mut path) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    failures.push(format!("{}: next_item failed: {e}", image.display()));
                    break;
                }
            }
        }

        image_counts.push((
            image.display().to_string(),
            inode_count,
            dir_item_count,
            dir_index_count,
            xattr_count,
        ));
    }

    assert!(
        failures.is_empty(),
        "item failures detected:\n{}",
        failures.join("\n")
    );

    for (name, inodes, dir_items, dir_indexes, xattrs) in &image_counts {
        assert!(
            *inodes >= 2000,
            "{name}: expected >= 2000 INODE_ITEMs, found {inodes}"
        );
        assert!(
            *dir_items >= 2000,
            "{name}: expected >= 2000 DIR_ITEM entries, found {dir_items}"
        );
        assert!(
            *dir_indexes >= 2000,
            "{name}: expected >= 2000 DIR_INDEX entries, found {dir_indexes}"
        );
        assert!(
            *xattrs >= 3,
            "{name}: expected >= 3 XATTR_ITEM entries, found {xattrs}"
        );
    }

    Ok(())
}

#[test]
fn default_subvolume_dir_item_in_root_tree() -> TestResult {
    let path = common::images_dir().join("single.raw");
    let fs = Fs::open(&path)?;

    let key = Key {
        objectid: objectid::ROOT_TREE_DIR,
        r#type: KeyType::DIR_ITEM,
        offset: name_hash(b"default"),
    };

    let (path, exact) = search_slot(&fs, &fs.tree_root, &key)?;
    assert!(exact, "key for 'default' DIR_ITEM not found in tree root");

    let Some((found_key, data)) = path_item(&path)? else {
        return Err("missing path item for default dir entry".into());
    };
    assert_eq!(found_key, key);

    let mut entries = dir_entries(data);
    let entry = entries.next().ok_or("expected dir entry")??;
    assert_eq!(entry.name, b"default");
    assert!(entries.next().is_none(), "expected exactly one entry");

    Ok(())
}
