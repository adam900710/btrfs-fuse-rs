//! Open the filesystems made by `scripts/mkimages.sh`.

mod common;

use btrfs_fuse::fs::Fs;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn all_expected_images_exist() -> TestResult {
    let images = common::load_images()?;
    for &name in &[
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
        let path = common::images_dir().join(format!("{name}.raw"));
        assert!(images.contains(&path), "{} is missing", path.display());
    }
    Ok(())
}

#[test]
fn open_every_image() -> TestResult {
    let mut failures = Vec::new();
    for image in common::load_images()? {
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
