//! Random access by byte offset, counting decoded characters and universal
//! newlines. A large file only costs one page plus an offset per visited page.
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const LIMIT: usize = 256 * 1024;

#[derive(Clone, Copy)]
enum Encoding {
    Utf8,
    Windows,
    Utf16(bool),
    Utf32(bool),
}

impl Encoding {
    fn detect(bytes: &[u8]) -> (Self, u64) {
        match bytes {
            [255, 254, 0, 0, ..] => (Self::Utf32(true), 4),
            [0, 0, 254, 255, ..] => (Self::Utf32(false), 4),
            [255, 254, ..] => (Self::Utf16(true), 2),
            [254, 255, ..] => (Self::Utf16(false), 2),
            _ if std::str::from_utf8(bytes).is_err_and(|e| e.error_len().is_some()) => {
                (Self::Windows, 0)
            }
            [239, 187, 191, ..] => (Self::Utf8, 3),
            _ => (Self::Utf8, 0),
        }
    }

    fn decode(self, bytes: &[u8]) -> (String, usize) {
        match self {
            Self::Utf8 => page(bytes.utf8_chunks().flat_map(|chunk| {
                let bad = chunk.invalid().len();
                chunk
                    .valid()
                    .chars()
                    .map(|ch| (ch, ch.len_utf8()))
                    .chain((bad != 0).then_some((char::REPLACEMENT_CHARACTER, bad)))
            })),
            Self::Windows => {
                let (s, _) = encoding_rs::WINDOWS_1251.decode_without_bom_handling(bytes);
                page(s.chars().map(|ch| (ch, 1)))
            }
            Self::Utf16(le) => {
                let pairs = bytes.chunks_exact(2);
                let rest = pairs.remainder();
                let units = pairs.map(|b| [b[0], b[1]]).map(if le {
                    u16::from_le_bytes
                } else {
                    u16::from_be_bytes
                });
                page(
                    char::decode_utf16(units)
                        .map(|c| {
                            let ch = c.unwrap_or(char::REPLACEMENT_CHARACTER);
                            (ch, ch.len_utf16() * 2)
                        })
                        .chain(
                            (!rest.is_empty()).then_some((char::REPLACEMENT_CHARACTER, rest.len())),
                        ),
                )
            }
            Self::Utf32(le) => {
                let units = bytes.chunks_exact(4);
                let rest = units.remainder();
                page(
                    units
                        .map(|b| [b[0], b[1], b[2], b[3]])
                        .map(if le {
                            u32::from_le_bytes
                        } else {
                            u32::from_be_bytes
                        })
                        .map(|v| (char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER), 4))
                        .chain(
                            (!rest.is_empty()).then_some((char::REPLACEMENT_CHARACTER, rest.len())),
                        ),
                )
            }
        }
    }
}

fn page(chars: impl Iterator<Item = (char, usize)>) -> (String, usize) {
    let mut chars = chars.peekable();
    let mut output = String::new();
    let mut used = 0;
    for _ in 0..LIMIT {
        let Some((ch, size)) = chars.next() else {
            break;
        };
        used += size;
        if ch == '\r' {
            if let Some((_, size)) = chars.next_if(|(c, _)| *c == '\n') {
                used += size;
            }
            output.push('\n');
        } else {
            output.push(ch);
        }
    }
    (output, used)
}

pub struct Document {
    path: PathBuf,
    encoding: Encoding,
    offsets: Vec<u64>,
    next: Option<u64>,
}

pub struct Page {
    pub label: &'static str,
    pub text: String,
    pub number: usize,
    pub more: bool,
}

/// # Errors
/// Returns the underlying I/O error if the file is unavailable.
pub fn open(path: &Path) -> io::Result<(Document, Page)> {
    let mut head = Vec::new();
    File::open(path)?.take(65536).read_to_end(&mut head)?;
    let (encoding, start) = Encoding::detect(&head);
    let mut doc = Document {
        path: path.to_owned(),
        encoding,
        offsets: vec![start],
        next: None,
    };
    let first = doc.read(start)?;
    Ok((doc, first))
}

impl Document {
    /// # Errors
    /// Fails for a missing page or if the file can no longer be read.
    pub fn turn(&mut self, forward: bool) -> io::Result<Page> {
        if forward {
            self.offsets.push(
                self.next
                    .ok_or_else(|| io::Error::other("Последняя страница"))?,
            );
        } else if self.offsets.len() > 1 {
            self.offsets.pop();
        } else {
            return Err(io::Error::other("Первая страница"));
        }
        self.read(self.offsets.last().copied().unwrap_or_default())
    }

    fn read(&mut self, offset: u64) -> io::Result<Page> {
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut buf = Vec::new();
        // Worst case is UTF-32 CRLF, plus lookahead for a following page.
        let width = match self.encoding {
            Encoding::Windows => 2,
            Encoding::Utf32(_) => 8,
            _ => 4,
        };
        file.take((LIMIT * width + 4) as u64)
            .read_to_end(&mut buf)?;
        let (text, used) = self.encoding.decode(&buf);
        self.next = (used < buf.len()).then_some(offset + used as u64);
        Ok(Page {
            label: match self.encoding {
                Encoding::Utf8 => "UTF-8",
                Encoding::Windows => "CP1251",
                Encoding::Utf16(_) => "UTF-16",
                Encoding::Utf32(_) => "UTF-32",
            },
            text,
            number: self.offsets.len(),
            more: self.next.is_some(),
        })
    }
}

#[must_use]
pub fn image_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn text_encodings_and_page_boundaries() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("test");
        let text = format!("\u{feff}{}🦀\r\nконец", "ю".repeat(LIMIT - 2));
        for (bytes, label) in [
            (text.as_bytes().to_vec(), "UTF-8"),
            (
                text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
                "UTF-16",
            ),
            (
                text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
                "UTF-16",
            ),
            (
                text.chars()
                    .flat_map(|ch| u32::from(ch).to_le_bytes())
                    .collect(),
                "UTF-32",
            ),
            (
                text.chars()
                    .flat_map(|ch| u32::from(ch).to_be_bytes())
                    .collect(),
                "UTF-32",
            ),
        ] {
            fs::write(&file, bytes).unwrap();
            let (mut doc, first) = open(&file).unwrap();
            assert!(first.more && first.text.ends_with("🦀\n"));
            assert_eq!(first.label, label);
            let second = doc.turn(true).unwrap();
            assert_eq!(second.text, "конец");
            assert!(!second.more);
            assert_eq!(doc.turn(false).unwrap().text, first.text);
        }
    }

    #[test]
    fn legacy_and_partial_probe() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("file");
        fs::write(&path, [0xcf, 0xf0, 0xe8, 0xe2, 0xe5, 0xf2]).unwrap();
        assert_eq!(open(&path).unwrap().1.text, "Привет");
        let text = format!("{}я", "x".repeat(65535));
        fs::write(&path, &text).unwrap();
        assert_eq!(open(&path).unwrap().1.text, text);
        assert!(image_extension(Path::new("x.JpEg")));
    }
}
