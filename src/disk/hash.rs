//! The hash of a name, the offset of a `DIR_ITEM` or `XATTR_ITEM` key.

/// `btrfs_name_hash()`: CRC32C of the name with the seed `~1` and no inversion of the
/// result.
///
/// `crc32c_append()` inverts the seed and the result, so a seed of `!(~1)` gives the raw
/// update that btrfs uses.
pub fn name_hash(name: &[u8]) -> u64 {
    u64::from(!crc32c::crc32c_append(1, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hashes `mkfs.btrfs` wrote as the key offsets of `DIR_ITEM` and `XATTR_ITEM`
    /// items for these names, as printed by `dump-tree`.
    #[test]
    fn hashes_of_names_on_disk() {
        let cases: &[(&str, u64)] = &[
            // The default subvolume, in the root tree.
            ("default", 0x8dbfc2d2),
            // Entries of the root directory.
            ("subvols", 0x0f7a7a2d),
            ("files", 0x56524003),
            ("links", 0x58a3544d),
            ("nested", 0x75b72da1),
            ("perm", 0xa47692a0),
            ("manydirs", 0xb2783bc5),
            ("names", 0xc030ba0a),
            ("empty", 0xf4eb679f),
            // Names with digits, a dash and a leading dot with a space.
            ("size-100", 0xd4cc2ded),
            ("f0000", 0xe108206d),
            ("f1999", 0x5759a66d),
            (".hidden file", 0xf0a30628),
            // Names that are not ASCII, hashed as UTF-8 bytes.
            ("h\u{e9}llo", 0xff2e6fcf),
            ("\u{65e5}\u{672c}\u{8a9e}", 0xf661c4c7),
            ("emoji-\u{1f642}", 0x98764b6f),
            // Names of extended attributes.
            ("user.dirattr", 0xde9edbff),
            ("user.test", 0x0629ae99),
        ];
        for &(name, hash) in cases {
            assert_eq!(name_hash(name.as_bytes()), hash, "{name}");
        }
    }

    /// The longest name, `BTRFS_NAME_LEN` bytes.
    #[test]
    fn hash_of_a_255_byte_name() {
        assert_eq!(name_hash("a".repeat(255).as_bytes()), 0x5b2224ae);
    }
}
