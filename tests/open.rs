//! Open the filesystems made by `scripts/mkimages.sh`.

use std::path::PathBuf;

use btrfs_fuse::fs::Fs;

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The directory of the single device images, `<name>.raw`.
fn images_dir() -> PathBuf {
    let base = match std::env::var_os("BTRFS_FUSE_TEST_IMAGES") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/images"),
    };
    base.join("single_dev_fs")
}

/// All `*.raw` images, sorted by name.
fn load_images() -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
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

#[test]
fn all_expected_images_exist() -> TestResult {
    let images = load_images()?;
    for name in [
        "single",
        "zlib",
        "zstd",
        "lzo",
        "subvol",
        "csum-xxhash",
        "csum-sha256",
        "csum-blake2",
        "dup",
    ] {
        let path = images_dir().join(format!("{name}.raw"));
        assert!(images.contains(&path), "{} is missing", path.display());
    }
    Ok(())
}

#[test]
fn open_every_image() -> TestResult {
    let mut failures = Vec::new();
    for image in load_images()? {
        match Fs::open(&image) {
            Ok(fs) => {
                if fs.devices.len() != 1 {
                    failures.push(format!("{}: {} devices", image.display(), fs.devices.len()));
                }
                if fs.tree_root.bytenr == 0 {
                    failures.push(format!("{}: no tree root", image.display()));
                }
            }
            Err(e) => failures.push(format!("{}: {e}", image.display())),
        }
    }
    assert!(
        failures.is_empty(),
        "failed to open:\n{}",
        failures.join("\n")
    );
    Ok(())
}
