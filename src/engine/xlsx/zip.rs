//! The zip files that Excel files are.

use rune_deflate::{DEFAULT_LEVEL, compress_raw, crc32, decompress_raw_limit};

const ENTRY: &[u8; 4] = b"PK\x03\x04";
const LISTED: &[u8; 4] = b"PK\x01\x02";
const END: &[u8; 4] = b"PK\x05\x06";
/// How long the record at the end is, without its comment, which has at most `u16::MAX` bytes.
const END_LEN: usize = 22;
/// January 1, 1980. The same table makes the same file on any day.
const DAY: u16 = 0x21;
/// Names are in UTF-8.
const UTF8: u16 = 0x800;
const ENCRYPTED: u16 = 1;
const STORED: u16 = 0;
const DEFLATED: u16 = 8;

pub fn write(parts: &[(String, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut list = Vec::new();
    for (name, text) in parts {
        let packed = compress_raw(text.as_bytes(), DEFAULT_LEVEL);
        let at = out.len() as u32;
        let mut head = Vec::new();
        for n in [20, UTF8, DEFLATED, 0, DAY] {
            head.extend(n.to_le_bytes());
        }
        for n in [
            crc32(text.as_bytes()),
            packed.len() as u32,
            text.len() as u32,
        ] {
            head.extend(n.to_le_bytes());
        }
        head.extend((name.len() as u16).to_le_bytes());
        head.extend([0; 2]);
        out.extend(ENTRY);
        out.extend(&head);
        out.extend(name.as_bytes());
        out.extend(packed);
        list.extend(LISTED);
        list.extend(20u16.to_le_bytes());
        list.extend(&head);
        // No comment, on the first disk, with no attributes.
        list.extend([0; 10]);
        list.extend(at.to_le_bytes());
        list.extend(name.as_bytes());
    }
    let (at, count) = (out.len() as u32, parts.len() as u16);
    out.extend(&list);
    out.extend(END);
    out.extend([0; 4]);
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend((list.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0; 2]);
    out
}

pub struct Archive<'a> {
    bytes: &'a [u8],
    entries: Vec<Entry>,
    /// How many more bytes may be unpacked.
    room: usize,
}

struct Entry {
    name: String,
    flags: u16,
    method: u16,
    crc: u32,
    packed: usize,
    at: usize,
}

const DAMAGED: &str = "The file is damaged or not complete.";

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*b.get(at..)?.first_chunk()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*b.get(at..)?.first_chunk()?))
}

impl<'a> Archive<'a> {
    /// `room` is how many bytes all that is read from it may unpack to.
    pub fn open(bytes: &'a [u8], room: usize) -> Result<Self, String> {
        let entries = Self::list(bytes).ok_or(DAMAGED)?;
        Ok(Self {
            bytes,
            entries,
            room,
        })
    }

    fn list(b: &[u8]) -> Option<Vec<Entry>> {
        let last = b.len().checked_sub(END_LEN)?;
        let first = last.saturating_sub(usize::from(u16::MAX));
        let end = (first..=last).rev().find(|i| b[*i..].starts_with(END))?;
        let count = u16_at(b, end + 10)?;
        let mut at = u32_at(b, end + 16)? as usize;
        let mut entries = Vec::new();
        for _ in 0..count {
            if !b.get(at..)?.starts_with(LISTED) {
                return None;
            }
            let [name, extra, comment] =
                [28, 30, 32].map(|i| u16_at(b, at + i).map_or(0, usize::from));
            let text = b.get(at + 46..at + 46 + name)?;
            entries.push(Entry {
                name: String::from_utf8_lossy(text).replace('\\', "/"),
                flags: u16_at(b, at + 8)?,
                method: u16_at(b, at + 10)?,
                crc: u32_at(b, at + 16)?,
                packed: u32_at(b, at + 20)? as usize,
                at: u32_at(b, at + 42)? as usize,
            });
            at += 46 + name + extra + comment;
        }
        Some(entries)
    }

    fn entry(&self, name: &str) -> Option<&Entry> {
        (self.entries.iter()).find(|e| e.name.eq_ignore_ascii_case(name))
    }

    pub fn has(&self, name: &str) -> bool {
        self.entry(name).is_some()
    }

    /// A part as text.
    pub fn read(&mut self, name: &str) -> Result<String, String> {
        let entry = self.entry(name).ok_or(DAMAGED)?;
        if entry.flags & ENCRYPTED != 0 {
            return Err("The file has a password. Save it without one, then import that.".into());
        }
        let packed = self.packed(entry).ok_or(DAMAGED)?;
        let bytes = match entry.method {
            STORED if packed.len() <= self.room => packed.to_vec(),
            DEFLATED => match decompress_raw_limit(packed, self.room) {
                Ok(bytes) => bytes,
                Err(rune_deflate::DeflateError::OutputLimitExceeded { .. }) => {
                    return Err(super::TOO_LARGE.into());
                }
                Err(_) => return Err(DAMAGED.into()),
            },
            STORED => return Err(super::TOO_LARGE.into()),
            _ => return Err(DAMAGED.into()),
        };
        if crc32(&bytes) != entry.crc {
            return Err(DAMAGED.into());
        }
        self.room -= bytes.len();
        String::from_utf8(bytes).map_err(|_| DAMAGED.into())
    }

    fn packed(&self, entry: &Entry) -> Option<&'a [u8]> {
        let b = self.bytes;
        if !b.get(entry.at..)?.starts_with(ENTRY) {
            return None;
        }
        // The name and extra data can have other lengths here than in the list.
        let name = usize::from(u16_at(b, entry.at + 26)?);
        let extra = usize::from(u16_at(b, entry.at + 28)?);
        let from = entry.at + 30 + name + extra;
        b.get(from..from.checked_add(entry.packed)?)
    }
}
