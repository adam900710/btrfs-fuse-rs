//! Shared test helpers for integration tests.

use std::path::PathBuf;

/// The directory of the single device images, `<name>.raw`.
pub fn images_dir() -> PathBuf {
    let base = match std::env::var_os("BTRFS_FUSE_TEST_IMAGES") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/images"),
    };
    base.join("single_dev_fs")
}

/// All `*.raw` images, sorted by name.
pub fn load_images() -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
    let dir = images_dir();
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) => {
            return Err(format!("{}: {e}, run scripts/mkimages.sh first", dir.display()).into());
        }
    };

    let mut images = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "raw") {
            images.push(path);
        }
    }
    images.sort();
    Ok(images)
}
