//! Bounds-checked views over the bytes of leaf items.

use std::fmt;

use zerocopy::FromBytes;

use crate::disk::btrfs_tree::{
    DirItem, FileExtentHeader, FileExtentItem, InodeExtref, InodeItem, InodeRef,
};
use crate::disk::consts::file_extent_type;

/// Why the bytes of an item can not be viewed.
///
/// These are only the bounds that a view needs to be made safely. Whether the item is valid,
/// like its exact size or the length of a name, is for the tree-checker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemError {
    /// A fixed size header does not fit in the item.
    TooShort,
    /// A name or data runs past the end of the item.
    Truncated,
}

impl fmt::Display for ItemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ItemError::TooShort => "item is shorter than header",
            ItemError::Truncated => "item data is truncated",
        })
    }
}

impl std::error::Error for ItemError {}

/// Parse an [`InodeItem`] from raw item data.
///
/// Only the start of the item is viewed, so the item must be at least `size_of::<InodeItem>()`
/// bytes. That it is not longer is for the tree-checker.
pub fn inode_item(data: &[u8]) -> Result<&InodeItem, ItemError> {
    let Ok((item, _)) = InodeItem::ref_from_prefix(data) else {
        return Err(ItemError::TooShort);
    };
    Ok(item)
}

/// A borrowed view of a directory or xattr entry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirEntry<'a> {
    pub item: &'a DirItem,
    pub name: &'a [u8],
    pub data: &'a [u8],
}

/// Iterator over consecutive [`DirItem`] entries in an item payload.
#[derive(Debug, Clone)]
pub struct DirEntries<'a> {
    rest: &'a [u8],
}

impl<'a> Iterator for DirEntries<'a> {
    type Item = Result<DirEntry<'a>, ItemError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let Ok((item, after_header)) = DirItem::ref_from_prefix(self.rest) else {
            self.rest = &[];
            return Some(Err(ItemError::TooShort));
        };
        let name_len = item.name_len.get() as usize;
        let data_len = item.data_len.get() as usize;
        let Some(total_len) = name_len.checked_add(data_len) else {
            self.rest = &[];
            return Some(Err(ItemError::Truncated));
        };
        if after_header.len() < total_len {
            self.rest = &[];
            return Some(Err(ItemError::Truncated));
        }
        let name = &after_header[..name_len];
        let data = &after_header[name_len..total_len];
        self.rest = &after_header[total_len..];
        Some(Ok(DirEntry { item, name, data }))
    }
}

/// Iterate over the directory or xattr entries in item data.
pub fn dir_entries(data: &[u8]) -> DirEntries<'_> {
    DirEntries { rest: data }
}

/// A borrowed view of an inode reference entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InodeRefEntry<'a> {
    pub index: u64,
    pub name: &'a [u8],
}

/// Iterator over consecutive [`InodeRef`] entries in an item payload.
#[derive(Debug, Clone)]
pub struct InodeRefs<'a> {
    rest: &'a [u8],
}

impl<'a> Iterator for InodeRefs<'a> {
    type Item = Result<InodeRefEntry<'a>, ItemError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let Ok((item, after_header)) = InodeRef::ref_from_prefix(self.rest) else {
            self.rest = &[];
            return Some(Err(ItemError::TooShort));
        };
        let name_len = item.name_len.get() as usize;
        if after_header.len() < name_len {
            self.rest = &[];
            return Some(Err(ItemError::Truncated));
        }
        let name = &after_header[..name_len];
        self.rest = &after_header[name_len..];
        Some(Ok(InodeRefEntry {
            index: item.index.get(),
            name,
        }))
    }
}

/// Iterate over the inode references in item data.
pub fn inode_refs(data: &[u8]) -> InodeRefs<'_> {
    InodeRefs { rest: data }
}

/// A borrowed view of an extended inode reference entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InodeExtrefEntry<'a> {
    pub parent: u64,
    pub index: u64,
    pub name: &'a [u8],
}

/// Iterator over consecutive [`InodeExtref`] entries in an item payload.
#[derive(Debug, Clone)]
pub struct InodeExtrefs<'a> {
    rest: &'a [u8],
}

impl<'a> Iterator for InodeExtrefs<'a> {
    type Item = Result<InodeExtrefEntry<'a>, ItemError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let Ok((item, after_header)) = InodeExtref::ref_from_prefix(self.rest) else {
            self.rest = &[];
            return Some(Err(ItemError::TooShort));
        };
        let name_len = item.name_len.get() as usize;
        if after_header.len() < name_len {
            self.rest = &[];
            return Some(Err(ItemError::Truncated));
        }
        let name = &after_header[..name_len];
        self.rest = &after_header[name_len..];
        Some(Ok(InodeExtrefEntry {
            parent: item.parent_objectid.get(),
            index: item.index.get(),
            name,
        }))
    }
}

/// Iterate over the extended inode references in item data.
pub fn inode_extrefs(data: &[u8]) -> InodeExtrefs<'_> {
    InodeExtrefs { rest: data }
}

/// A borrowed view of a file extent item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FileExtent<'a> {
    /// An inline extent: the header, and the data that follows it.
    Inline {
        header: &'a FileExtentHeader,
        data: &'a [u8],
    },
    /// Any other type of extent (regular, prealloc, and unknown types):
    /// the whole item.
    Extent(&'a FileExtentItem),
}

/// Parse a [`FileExtent`] view from raw item data.
///
/// For an inline extent, only the header and its trailing data are viewed.
/// Other extent types must be at least `size_of::<FileExtentItem>()` bytes.
/// Whether the extent type is known, sizes and alignment match, or trailing
/// bytes follow a non-inline extent is for the tree-checker.
pub fn file_extent(data: &[u8]) -> Result<FileExtent<'_>, ItemError> {
    let Ok((header, rest)) = FileExtentHeader::ref_from_prefix(data) else {
        return Err(ItemError::TooShort);
    };
    if header.r#type == file_extent_type::INLINE {
        return Ok(FileExtent::Inline { header, data: rest });
    }
    let Ok((item, _)) = FileExtentItem::ref_from_prefix(data) else {
        return Err(ItemError::TooShort);
    };
    Ok(FileExtent::Extent(item))
}
