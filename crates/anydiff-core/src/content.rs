use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    /// The text has no line break.
    None,
    Lf,
    CrLf,
    Cr,
    Mixed,
}

/// How text is stored in a file. `encode` uses it to write the text back with the same bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextFormat {
    pub encoding: &'static Encoding,
    pub bom: bool,
    pub line_ending: LineEnding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// Decoded text without the BOM. Line breaks are kept as they are in the file.
    /// `lossless` is false if encoding the text again does not give the same bytes.
    Text {
        text: String,
        format: TextFormat,
        lossless: bool,
    },
    Binary(Vec<u8>),
}

/// Git treats a file as binary if this many leading bytes contain a NUL byte.
const BINARY_PROBE_LEN: usize = 8000;

/// Decodes file bytes.
///
/// A BOM sets the encoding. Without a BOM, a NUL byte in the first 8000 bytes means binary, as in Git.
/// Then the bytes are UTF-8 if they are valid UTF-8.
/// Otherwise chardetng guesses a legacy encoding.
pub fn decode(bytes: Vec<u8>) -> Content {
    if let Some((encoding, bom_len)) = Encoding::for_bom(&bytes) {
        let (text, had_errors) = encoding.decode_without_bom_handling(&bytes[bom_len..]);
        return text_content(text.into_owned(), encoding, true, &bytes, had_errors);
    }
    if bytes[..bytes.len().min(BINARY_PROBE_LEN)].contains(&0) {
        return Content::Binary(bytes);
    }
    match String::from_utf8(bytes) {
        Ok(text) => {
            let line_ending = line_ending(&text);
            Content::Text {
                text,
                format: TextFormat {
                    encoding: UTF_8,
                    bom: false,
                    line_ending,
                },
                lossless: true,
            }
        }
        Err(err) => {
            let bytes = err.into_bytes();
            let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
            detector.feed(&bytes, true);
            let encoding = detector.guess(None, Utf8Detection::Deny);
            let (text, had_errors) = encoding.decode_without_bom_handling(&bytes);
            text_content(text.into_owned(), encoding, false, &bytes, had_errors)
        }
    }
}

fn text_content(
    text: String,
    encoding: &'static Encoding,
    bom: bool,
    original: &[u8],
    had_errors: bool,
) -> Content {
    let format = TextFormat {
        encoding,
        bom,
        line_ending: line_ending(&text),
    };
    let lossless = !had_errors && encode(&text, &format) == original;
    Content::Text {
        text,
        format,
        lossless,
    }
}

/// Encodes text with the encoding and BOM of `format`. Line breaks are written as they are in `text`.
pub fn encode(text: &str, format: &TextFormat) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 3);
    if format.encoding == UTF_16LE || format.encoding == UTF_16BE {
        let little_endian = format.encoding == UTF_16LE;
        if format.bom {
            out.extend_from_slice(if little_endian {
                &[0xFF, 0xFE]
            } else {
                &[0xFE, 0xFF]
            });
        }
        for unit in text.encode_utf16() {
            let bytes = if little_endian {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            };
            out.extend_from_slice(&bytes);
        }
        return out;
    }
    if format.bom && format.encoding == UTF_8 {
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    let (bytes, _, _) = format.encoding.encode(text);
    out.extend_from_slice(&bytes);
    out
}

/// The first character of a text that the encoding of `format` does not have.
/// `encode` writes such a character as a numeric HTML entity.
pub fn missing_character(text: &str, format: &TextFormat) -> Option<char> {
    let missing = |text: &str| {
        // `encode` writes UTF-16 on its own, and it has every character.
        format.encoding.output_encoding() == format.encoding && format.encoding.encode(text).2
    };
    let mut buffer = [0; 4];
    missing(text)
        .then(|| text.chars().find(|c| missing(c.encode_utf8(&mut buffer))))
        .flatten()
}

pub fn line_ending(text: &str) -> LineEnding {
    let (mut lf, mut crlf, mut cr) = (false, false, false);
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                crlf = true;
                i += 1;
            }
            b'\r' => cr = true,
            b'\n' => lf = true,
            _ => {}
        }
        i += 1;
    }
    match (lf, crlf, cr) {
        (false, false, false) => LineEnding::None,
        (true, false, false) => LineEnding::Lf,
        (false, true, false) => LineEnding::CrLf,
        (false, false, true) => LineEnding::Cr,
        _ => LineEnding::Mixed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(content: &Content) -> (&str, TextFormat, bool) {
        match content {
            Content::Text {
                text,
                format,
                lossless,
            } => (text, *format, *lossless),
            Content::Binary(_) => panic!("expected text"),
        }
    }

    fn assert_round_trip(bytes: &[u8]) {
        let content = decode(bytes.to_vec());
        let (text, format, lossless) = text_of(&content);
        assert!(lossless);
        assert_eq!(encode(text, &format), bytes);
    }

    #[test]
    fn characters_that_the_encoding_lacks() {
        let format = |encoding| TextFormat {
            encoding,
            bom: false,
            line_ending: LineEnding::Lf,
        };
        let latin = format(encoding_rs::WINDOWS_1252);
        assert_eq!(missing_character("caff\u{e8} \u{20ac}\n", &latin), None);
        assert_eq!(
            missing_character("caff\u{e8} \u{2192} \u{6f22}\n", &latin),
            Some('\u{2192}')
        );
        for encoding in [UTF_8, UTF_16LE, UTF_16BE] {
            assert_eq!(missing_character("\u{2192}", &format(encoding)), None);
        }
    }

    #[test]
    fn utf8_without_bom() {
        let content = decode("caffè\n".as_bytes().to_vec());
        let (text, format, _) = text_of(&content);
        assert_eq!(text, "caffè\n");
        assert_eq!(format.encoding, UTF_8);
        assert!(!format.bom);
        assert_round_trip("caffè\n".as_bytes());
    }

    #[test]
    fn utf8_with_bom() {
        let bytes = b"\xEF\xBB\xBFhello\r\n";
        let content = decode(bytes.to_vec());
        let (text, format, _) = text_of(&content);
        assert_eq!(text, "hello\r\n");
        assert!(format.bom);
        assert_eq!(format.line_ending, LineEnding::CrLf);
        assert_round_trip(bytes);
    }

    #[test]
    fn utf16_with_bom() {
        let mut le = vec![0xFF, 0xFE];
        let mut be = vec![0xFE, 0xFF];
        for unit in "hé\n".encode_utf16() {
            le.extend_from_slice(&unit.to_le_bytes());
            be.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(text_of(&decode(le.clone())).1.encoding, UTF_16LE);
        assert_eq!(text_of(&decode(be.clone())).1.encoding, UTF_16BE);
        assert_eq!(text_of(&decode(le.clone())).0, "hé\n");
        assert_round_trip(&le);
        assert_round_trip(&be);
    }

    #[test]
    fn legacy_encoding_is_guessed() {
        let bytes = b"Questo \xE8 un caff\xE8 molto buono, perch\xE9 s\xEC.\n";
        let content = decode(bytes.to_vec());
        let (text, format, _) = text_of(&content);
        assert_eq!(format.encoding, encoding_rs::WINDOWS_1252);
        assert_eq!(text, "Questo è un caffè molto buono, perché sì.\n");
        assert_round_trip(bytes);
    }

    #[test]
    fn nul_byte_is_binary() {
        assert!(matches!(
            decode(b"PK\x03\x04\x00\x00".to_vec()),
            Content::Binary(_)
        ));
    }

    #[test]
    fn nul_after_probe_is_text() {
        let mut bytes = vec![b'a'; BINARY_PROBE_LEN];
        bytes.push(0);
        assert!(matches!(decode(bytes), Content::Text { .. }));
    }

    #[test]
    fn empty_is_text() {
        let content = decode(Vec::new());
        let (text, format, lossless) = text_of(&content);
        assert_eq!(text, "");
        assert_eq!(format.line_ending, LineEnding::None);
        assert!(lossless);
    }

    #[test]
    fn line_endings() {
        assert_eq!(line_ending("a"), LineEnding::None);
        assert_eq!(line_ending("a\nb\n"), LineEnding::Lf);
        assert_eq!(line_ending("a\r\nb\r\n"), LineEnding::CrLf);
        assert_eq!(line_ending("a\rb\r"), LineEnding::Cr);
        assert_eq!(line_ending("a\r\nb\n"), LineEnding::Mixed);
    }
}
