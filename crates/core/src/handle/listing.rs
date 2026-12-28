//! What a listing of a directory is read into and the entries that are read out of it.

use std::io;
use std::mem::offset_of;

use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ID_EXTD_DIR_INFO,
};

use super::FileId;

pub(super) const BUFFER_SIZE: usize = 64 * 1024;

/// The name is good until the listing moves on to the next entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'listing> {
    pub name: &'listing str,
    pub size: u64,
    pub last_write: u64,
    pub last_activity: u64,
    pub kind: Kind,
    pub id: FileId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    /// A junction, a symlink or any other reparse point, whatever it points at.
    Link,
}

impl Kind {
    fn of(attributes: u32) -> Self {
        if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            Self::Link
        } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            Self::Directory
        } else {
            Self::File
        }
    }
}

/// Takes its memory when it is first listed into.
#[derive(Debug, Default)]
pub struct Buffer {
    bytes: Vec<u8>,
    name: String,
}

impl Buffer {
    #[cfg(test)]
    pub(crate) fn address(&self) -> *const u8 {
        self.bytes.as_ptr()
    }

    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        self.bytes.capacity()
    }

    pub(super) fn parts(&mut self) -> io::Result<(&mut [u8], &mut String)> {
        self.bytes.resize(BUFFER_SIZE + 8, 0);
        let skip = self.bytes.as_ptr().align_offset(8);
        let end = skip.saturating_add(BUFFER_SIZE);
        let bytes = self.bytes.get_mut(skip..end);
        let bytes = bytes.ok_or(io::Error::from(io::ErrorKind::OutOfMemory))?;
        Ok((bytes, &mut self.name))
    }
}

pub(super) fn parse(
    bytes: &[u8],
    name: &mut String,
    visit: &mut dyn FnMut(Entry<'_>),
) -> io::Result<()> {
    let corrupt = io::Error::from(io::ErrorKind::InvalidData);
    let number = |record: &[u8], offset: usize| {
        let field = record.get(offset..offset + 4)?;
        Some(u32::from_le_bytes(field.try_into().ok()?))
    };
    let wide = |record: &[u8], offset: usize| {
        let field = record.get(offset..offset + 8)?;
        Some(u64::from_le_bytes(field.try_into().ok()?))
    };
    let mut record = bytes;
    loop {
        let fields = (
            number(record, offset_of!(FILE_ID_EXTD_DIR_INFO, NextEntryOffset)),
            number(record, offset_of!(FILE_ID_EXTD_DIR_INFO, FileAttributes)),
            wide(record, offset_of!(FILE_ID_EXTD_DIR_INFO, EndOfFile)),
            number(record, offset_of!(FILE_ID_EXTD_DIR_INFO, FileNameLength)),
            wide(record, offset_of!(FILE_ID_EXTD_DIR_INFO, LastWriteTime)),
            wide(record, offset_of!(FILE_ID_EXTD_DIR_INFO, CreationTime)),
            wide(record, offset_of!(FILE_ID_EXTD_DIR_INFO, LastAccessTime)),
        );
        let (
            Some(next),
            Some(attributes),
            Some(size),
            Some(name_length),
            Some(last_write),
            Some(created),
            Some(accessed),
        ) = fields
        else {
            return Err(corrupt);
        };
        let name_start = offset_of!(FILE_ID_EXTD_DIR_INFO, FileName);
        let name_end = name_start.saturating_add(name_length as usize);
        let fits = name_length.is_multiple_of(2) && (next == 0 || name_end <= next as usize);
        let id_start = offset_of!(FILE_ID_EXTD_DIR_INFO, FileId);
        let id = record.get(id_start..id_start + 16);
        let id = id.and_then(|bytes| <[u8; 16]>::try_from(bytes).ok());
        let units = record.get(name_start..name_end).filter(|_| fits);
        let Some((units, id)) = units.zip(id) else {
            return Err(corrupt);
        };
        let units = units.as_chunks::<2>().0.iter();
        let units = units.map(|pair| u16::from_le_bytes(*pair));
        name.clear();
        let mut letters = char::decode_utf16(units);
        let is_unicode = letters.all(|letter| letter.map(|letter| name.push(letter)).is_ok());
        if is_unicode && !matches!(name.as_str(), "." | "..") {
            visit(Entry {
                name,
                size,
                last_write,
                last_activity: last_activity(last_write, created, accessed),
                kind: Kind::of(attributes),
                id: FileId(u128::from_le_bytes(id)),
            });
        }
        if next == 0 {
            return Ok(());
        }
        let Some(rest) = record.get(next as usize..) else {
            return Err(corrupt);
        };
        record = rest;
    }
}

pub(crate) fn last_activity(written: u64, created: u64, accessed: u64) -> u64 {
    if written == 0 || created == 0 || accessed == 0 {
        return 0;
    }
    written.max(created).max(accessed)
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    fn record(next: u32, attributes: u32, size: u64, name: &[u16]) -> Vec<u8> {
        let name_start = offset_of!(FILE_ID_EXTD_DIR_INFO, FileName);
        let mut bytes = vec![0_u8; name_start];
        let mut put = |offset: usize, value: &[u8]| {
            bytes[offset..offset + value.len()].copy_from_slice(value);
        };
        put(
            offset_of!(FILE_ID_EXTD_DIR_INFO, NextEntryOffset),
            &next.to_le_bytes(),
        );
        put(
            offset_of!(FILE_ID_EXTD_DIR_INFO, FileAttributes),
            &attributes.to_le_bytes(),
        );
        put(
            offset_of!(FILE_ID_EXTD_DIR_INFO, EndOfFile),
            &size.to_le_bytes(),
        );
        let name_length = u32::try_from(name.len() * 2).unwrap();
        put(
            offset_of!(FILE_ID_EXTD_DIR_INFO, FileNameLength),
            &name_length.to_le_bytes(),
        );
        bytes.extend(name.iter().flat_map(|unit| unit.to_le_bytes()));
        bytes
    }

    fn record_with_name_length(length: u32) -> Vec<u8> {
        let mut bytes = record(0, 0, 0, &utf16("name"));
        let offset = offset_of!(FILE_ID_EXTD_DIR_INFO, FileNameLength);
        bytes[offset..offset + 4].copy_from_slice(&length.to_le_bytes());
        bytes
    }

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn parse_reads_every_record_and_skips_dots_and_broken_names() {
        let first = record(120, FILE_ATTRIBUTE_DIRECTORY, 0, &utf16("."));
        let second = record(120, 0, 0x1_0000_0005, &utf16("big.bin"));
        let third = record(120, 0, 7, &[0xD800]);
        let fourth = record(0, FILE_ATTRIBUTE_DIRECTORY, 0, &utf16("Folder"));
        let mut bytes = Vec::new();
        for part in [first, second, third, fourth] {
            bytes.extend(part);
            bytes.resize(bytes.len().next_multiple_of(120), 0);
        }
        let mut entries = Vec::new();
        let mut visit =
            |entry: Entry<'_>| entries.push((entry.name.to_owned(), entry.size, entry.kind));

        parse(&bytes, &mut String::new(), &mut visit).unwrap();

        let expected = [
            ("big.bin".to_owned(), 0x1_0000_0005, Kind::File),
            ("Folder".to_owned(), 0, Kind::Directory),
        ];
        assert_eq!(entries, expected);
    }

    #[rstest]
    #[case::shorter_than_a_record(vec![0; 40])]
    #[case::name_runs_past_the_end(record(0, 0, 0, &utf16("name")).split_last().unwrap().1.to_vec())]
    #[case::next_record_is_past_the_end(record(4096, 0, 0, &utf16("name")))]
    #[case::name_runs_into_the_next_record([record(70, 0, 0, &utf16("name")), vec![0; 200]].concat())]
    #[case::name_length_is_odd(record_with_name_length(3))]
    fn parse_refuses_a_buffer_that_does_not_hold_what_it_claims(#[case] bytes: Vec<u8>) {
        let error = parse(&bytes, &mut String::new(), &mut |_| {}).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
