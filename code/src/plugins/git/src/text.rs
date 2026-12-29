//! A file's text, in lines, and how a version kept by git becomes that of a
//! buffer and back.

/// Lines of bytes. The last one may be without a newline.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text {
    bytes: Vec<u8>,
    /// Where each line's newline is (or would be).
    ends: Vec<usize>,
}

impl Text {
    pub fn new(bytes: Vec<u8>) -> Self {
        let mut ends: Vec<usize> = bytes.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| i).collect();
        if bytes.last().is_some_and(|b| *b != b'\n') {
            ends.push(bytes.len());
        }
        Self { bytes, ends }
    }

    /// `lines`, the last with a newline if `eol`.
    pub fn from_lines<'a>(lines: impl IntoIterator<Item = &'a [u8]>, eol: bool) -> Self {
        let mut bytes = Vec::new();
        for line in lines {
            bytes.extend_from_slice(line);
            bytes.push(b'\n');
        }
        if !eol {
            bytes.pop();
        }
        Self::new(bytes)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// Whether the last line has a newline (so it is without lines).
    pub fn eol(&self) -> bool {
        self.bytes.last().is_none_or(|b| *b == b'\n')
    }

    /// Line `i`, without its newline.
    pub fn line(&self, i: usize) -> &[u8] {
        let start = if i == 0 { 0 } else { self.ends[i - 1] + 1 };
        &self.bytes[start..self.ends[i]]
    }

    pub fn lines(&self, range: std::ops::Range<usize>) -> impl Iterator<Item = &[u8]> {
        range.map(|i| self.line(i))
    }
}

/// How the file is written where git keeps it, when not as the buffer has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Format {
    pub bom: bool,
    pub crlf: bool,
    /// Its encoding, when not UTF-8.
    pub encoding: Option<String>,
}

const BOM: &[u8] = b"\xef\xbb\xbf";

/// Converts bytes `(text, from, to)`; `None` when that can't be done.
pub type Iconv<'a> = &'a dyn Fn(&[u8], &str, &str) -> Option<Vec<u8>>;

/// The text of `blob` as a buffer has it: one whose `'fileformat'` is `dos`,
/// if so, and whose `'fileencoding'` is `encoding`.
pub fn decode(blob: &[u8], dos: bool, encoding: &str, iconv: Iconv) -> (Text, Format) {
    let mut format = Format::default();
    let mut bytes = blob;
    if let Some(rest) = blob.strip_prefix(BOM) {
        (bytes, format.bom) = (rest, true);
    }
    let mut converted = None;
    if !matches!(encoding, "" | "utf-8" | "utf8") {
        // Git may keep it as UTF-8 all the same (`working-tree-encoding`).
        let utf8 = std::str::from_utf8(bytes).is_ok() && !bytes.is_ascii();
        if !utf8 && let Some(text) = iconv(bytes, encoding, "utf-8") {
            converted = Some(text);
            format.encoding = Some(encoding.into());
        }
    }
    let mut bytes = converted.unwrap_or_else(|| bytes.to_vec());
    if dos {
        let before = bytes.len();
        let mut plain = Vec::with_capacity(before);
        for (i, b) in bytes.iter().enumerate() {
            if !(*b == b'\r' && bytes.get(i + 1) == Some(&b'\n')) {
                plain.push(*b);
            }
        }
        // `core.autocrlf` keeps none.
        format.crlf = plain.len() < before || before == 0;
        bytes = plain;
    }
    (Text::new(bytes), format)
}

/// `text` as git keeps it.
pub fn encode(text: &Text, format: &Format, iconv: Iconv) -> Option<Vec<u8>> {
    let mut bytes = text.bytes().to_vec();
    if format.crlf {
        let mut out = Vec::with_capacity(bytes.len() + text.len());
        for b in bytes {
            if b == b'\n' {
                out.push(b'\r');
            }
            out.push(b);
        }
        bytes = out;
    }
    if let Some(encoding) = &format.encoding {
        bytes = iconv(&bytes, "utf-8", encoding)?;
    }
    if format.bom {
        bytes.splice(0..0, BOM.iter().copied());
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latin1(text: &[u8], from: &str, to: &str) -> Option<Vec<u8>> {
        match (from, to) {
            ("latin1", "utf-8") => Some(text.iter().map(|b| *b as char).collect::<String>().into_bytes()),
            ("utf-8", "latin1") => {
                std::str::from_utf8(text).ok()?.chars().map(|c| u8::try_from(c as u32).ok()).collect()
            },
            _ => None,
        }
    }

    #[test]
    fn lines_and_the_last_newline() {
        let t = Text::new(b"a\n\nb".to_vec());
        assert_eq!((t.len(), t.eol()), (3, false));
        assert_eq!(t.lines(0..3).collect::<Vec<_>>(), [&b"a"[..], b"", b"b"]);
        let t = Text::new(b"a\n".to_vec());
        assert_eq!((t.len(), t.eol()), (1, true));
        let t = Text::new(Vec::new());
        assert_eq!((t.len(), t.eol()), (0, true));
        assert_eq!(Text::from_lines([&b"a"[..], b"b"], false).bytes(), b"a\nb");
        assert_eq!(Text::from_lines([&b""[..]], true).bytes(), b"\n");
        assert_eq!(Text::from_lines([], false).bytes(), b"");
    }

    #[test]
    fn a_blob_becomes_a_buffers_text_and_back() {
        let there_and_back = |blob: &[u8], dos, encoding: &str, text: &[u8]| {
            let (got, format) = decode(blob, dos, encoding, &latin1);
            assert_eq!(got.bytes(), text);
            assert_eq!(encode(&got, &format, &latin1).unwrap(), blob);
        };
        there_and_back(b"a\nb\n", false, "utf-8", b"a\nb\n");
        there_and_back(b"a\r\nb\r\n", true, "", b"a\nb\n");
        there_and_back(b"a\r\nb", true, "", b"a\nb");
        // autocrlf: none in git.
        there_and_back(b"a\nb\n", true, "", b"a\nb\n");
        there_and_back(b"a\r\n", false, "", b"a\r\n");
        there_and_back(b"\xef\xbb\xbfa\n", false, "utf-8", b"a\n");
        there_and_back(b"caf\xe9\n", false, "latin1", "café\n".as_bytes());
        there_and_back("café\n".as_bytes(), false, "latin1", "café\n".as_bytes());
    }

    #[test]
    fn what_the_encoding_lacks_is_not_written() {
        let (_, format) = decode(b"a\n", false, "latin1", &latin1);
        assert_eq!(encode(&Text::new("é\n".into()), &format, &latin1).unwrap(), b"\xe9\n");
        assert!(encode(&Text::new("→\n".into()), &format, &latin1).is_none());
    }
}
