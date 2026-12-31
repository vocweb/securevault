use super::Error;
use encoding_rs::{self as rs, DecoderResult, EncoderResult};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Legacy {
    codec: &'static rs::Encoding,
    original_only: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Utf16LeBare,
    Utf16BeBare,
    Latin1,
    Legacy(Legacy),
}

impl Encoding {
    // BOM はファイルの属性なので、選択肢を増やさず読み込み時に判定する。
    // BOM là thuộc tính của tệp, xác định khi đọc thay vì thêm mục vào bộ chọn.
    pub const CATALOG: &'static [Self] = &[
        Self::legacy(rs::BIG5),
        Self::legacy(rs::EUC_JP),
        Self::legacy(rs::EUC_KR),
        Self::legacy(rs::GBK),
        Self::legacy(rs::IBM866),
        Self::legacy(rs::ISO_2022_JP),
        Self::Latin1,
        Self::legacy(rs::ISO_8859_10),
        Self::legacy(rs::ISO_8859_13),
        Self::legacy(rs::ISO_8859_14),
        Self::legacy(rs::ISO_8859_15),
        Self::legacy(rs::ISO_8859_16),
        Self::legacy(rs::ISO_8859_2),
        Self::legacy(rs::ISO_8859_3),
        Self::legacy(rs::ISO_8859_4),
        Self::legacy(rs::ISO_8859_5),
        Self::legacy(rs::ISO_8859_6),
        Self::legacy(rs::ISO_8859_7),
        Self::legacy(rs::ISO_8859_8),
        Self::legacy(rs::ISO_8859_8_I),
        Self::legacy(rs::KOI8_R),
        Self::legacy(rs::KOI8_U),
        Self::legacy(rs::SHIFT_JIS),
        Self::Utf16Be,
        Self::Utf16Le,
        Self::Utf8,
        Self::legacy(rs::GB18030),
        Self::legacy(rs::MACINTOSH),
        Self::legacy(rs::WINDOWS_1250),
        Self::legacy(rs::WINDOWS_1251),
        Self::legacy(rs::WINDOWS_1252),
        Self::legacy(rs::WINDOWS_1253),
        Self::legacy(rs::WINDOWS_1254),
        Self::legacy(rs::WINDOWS_1255),
        Self::legacy(rs::WINDOWS_1256),
        Self::legacy(rs::WINDOWS_1257),
        Self::legacy(rs::WINDOWS_1258),
        Self::legacy(rs::WINDOWS_874),
        Self::legacy(rs::X_MAC_CYRILLIC),
    ];

    const fn legacy(codec: &'static rs::Encoding) -> Self {
        Self::Legacy(Legacy {
            codec,
            original_only: false,
        })
    }

    pub(super) fn requires_original_bytes(self) -> bool {
        matches!(self, Self::Legacy(legacy) if legacy.original_only)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le | Self::Utf16LeBare => "UTF-16 LE",
            Self::Utf16Be | Self::Utf16BeBare => "UTF-16 BE",
            Self::Latin1 => "ISO-8859-1",
            Self::Legacy(legacy) => legacy.codec.name(),
        }
    }

    fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf8Bom => b"\xef\xbb\xbf",
            Self::Utf16Le => b"\xff\xfe",
            Self::Utf16Be => b"\xfe\xff",
            _ => &[],
        }
    }

    fn for_read(bytes: &[u8], selected: Option<Self>) -> Self {
        match selected {
            None => Self::detect(bytes),
            Some(Self::Utf8) if bytes.starts_with(Self::Utf8Bom.bom()) => Self::Utf8Bom,
            Some(Self::Utf16Le | Self::Utf16LeBare) => {
                if bytes.starts_with(Self::Utf16Le.bom()) {
                    Self::Utf16Le
                } else {
                    Self::Utf16LeBare
                }
            }
            Some(Self::Utf16Be | Self::Utf16BeBare) => {
                if bytes.starts_with(Self::Utf16Be.bom()) {
                    Self::Utf16Be
                } else {
                    Self::Utf16BeBare
                }
            }
            Some(encoding) => encoding,
        }
    }

    fn detect(bytes: &[u8]) -> Self {
        [Self::Utf8Bom, Self::Utf16Le, Self::Utf16Be]
            .into_iter()
            .find(|encoding| bytes.starts_with(encoding.bom()))
            .unwrap_or_else(|| {
                let sample = &bytes[..bytes.len().min(1024)];
                let (words, _) = sample.as_chunks::<2>();
                let mut zeros = [0usize; 2];
                for pair in words {
                    zeros[0] += usize::from(pair[0] == 0);
                    zeros[1] += usize::from(pair[1] == 0);
                }
                // 片側に NUL が偏っていても、制御文字の列はバイナリとみなす。
                // NUL lệch về một phía chưa đủ: chuỗi mã điều khiển vẫn là dữ liệu nhị phân.
                for (high, encoding) in [(1, Self::Utf16LeBare), (0, Self::Utf16BeBare)] {
                    if words.len() >= 2
                        && zeros[high] > 4 * zeros[1 - high]
                        && zeros[high] * 16 >= sample.len()
                        && words.iter().all(|pair| {
                            let unit = u16::from_be_bytes([pair[high], pair[1 - high]]);
                            matches!(unit, 9 | 10 | 12 | 13 | 32..=126 | 160..=0xfffd)
                        })
                    {
                        return encoding;
                    }
                }
                Self::Utf8
            })
    }

    pub(super) fn decode(bytes: &[u8], selected: Option<Self>) -> Result<(Self, String), Error> {
        let headers: &[&[u8]] = &[
            b"\x89PNG\r\n\x1a\n",
            b"\xff\xd8\xff",
            b"GIF87a",
            b"GIF89a",
            b"%PDF-",
            b"PK\x03\x04",
            b"PK\x05\x06",
            b"PK\x07\x08",
            b"\x1f\x8b\x08",
            b"\x7fELF",
            b"RIFF",
            b"OggS",
            b"fLaC",
        ];
        if headers.iter().any(|header| bytes.starts_with(header)) {
            return Err(Error::Binary);
        }
        let mut encoding = Self::for_read(bytes, selected);
        let body = bytes.strip_prefix(encoding.bom()).ok_or(Error::Decode)?;
        let codec = match encoding {
            Self::Utf16Le | Self::Utf16LeBare => rs::UTF_16LE,
            Self::Utf16Be | Self::Utf16BeBare => rs::UTF_16BE,
            _ if body.contains(&0) => return Err(Error::Binary),
            // WHATWG では Latin-1 は windows-1252 の別名だが、0x80–9F は異なる。
            // WHATWG dùng Latin-1 làm bí danh của windows-1252 dù vùng 0x80–9F khác nhau.
            Self::Latin1 => return Ok((encoding, body.iter().copied().map(char::from).collect())),
            Self::Utf8 | Self::Utf8Bom => rs::UTF_8,
            Self::Legacy(legacy) => legacy.codec,
        };
        let text = codec
            .decode_without_bom_handling_and_without_replacement(body)
            .ok_or(Error::Decode)?;
        if let Self::Legacy(legacy) = &mut encoding {
            // 複数のバイト列が同じ文字になる場合、元の表現を復元できない。
            // Khi nhiều dãy byte cùng cho một ký tự, mã hoá lại có thể làm mất byte gốc.
            legacy.original_only = !codec.is_single_byte() && !legacy.encodes_as(&text, body);
        }
        Ok((encoding, text.into_owned()))
    }

    pub(super) fn encode(self, text: &str) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::new();
        if !matches!(self, Self::Legacy(_)) {
            bytes.reserve(self.bom().len() + text.len());
            bytes.extend_from_slice(self.bom());
        }
        match self {
            Self::Utf8 | Self::Utf8Bom => bytes.extend_from_slice(text.as_bytes()),
            Self::Utf16Le | Self::Utf16LeBare => {
                bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes))
            }
            Self::Utf16Be | Self::Utf16BeBare => {
                bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes))
            }
            Self::Latin1 => {
                for ch in text.chars() {
                    bytes.push(u8::try_from(ch).map_err(|_| Error::Encode)?);
                }
            }
            Self::Legacy(legacy) => return legacy.encode(text),
        }
        Ok(bytes)
    }
}

impl Legacy {
    // 比較用にファイル全体の複製を作らず、変換器の状態をブロック間で維持する。
    // So sánh theo khối, giữ trạng thái bộ chuyển mã mà không sao chép cả tệp để đối chiếu.
    fn encodes_as(self, mut text: &str, mut bytes: &[u8]) -> bool {
        let mut encoder = self.codec.new_encoder();
        let mut block = [0; 4096];
        loop {
            let (state, read, written) =
                encoder.encode_from_utf8_without_replacement(text, &mut block, true);
            let Some(rest) = bytes.strip_prefix(&block[..written]) else {
                return false;
            };
            match state {
                EncoderResult::Unmappable(_) => return false,
                EncoderResult::InputEmpty => return rest.is_empty(),
                EncoderResult::OutputFull => {
                    text = &text[read..];
                    bytes = rest;
                }
            }
        }
    }

    fn encode(self, text: &str) -> Result<Vec<u8>, Error> {
        if self.original_only {
            return Err(Error::Encode);
        }
        let (bytes, _, errors) = self.codec.encode(text);
        if errors {
            return Err(Error::Encode);
        }
        // Shift_JIS の円記号などは、変換が成功しても別の文字として読み戻される。
        // Dấu yên trong Shift_JIS có thể mã hoá thành công nhưng đọc lại thành ký tự khác.
        if !self.codec.is_single_byte() {
            let mut decoder = self.codec.new_decoder_without_bom_handling();
            let mut input = bytes.as_ref();
            let mut expected = text.as_bytes();
            let mut block = [0; 4096];
            loop {
                let (state, read, written) =
                    decoder.decode_to_utf8_without_replacement(input, &mut block, true);
                expected = expected
                    .strip_prefix(&block[..written])
                    .ok_or(Error::Encode)?;
                match state {
                    DecoderResult::Malformed(..) => return Err(Error::Encode),
                    DecoderResult::InputEmpty if expected.is_empty() => break,
                    DecoderResult::InputEmpty => return Err(Error::Encode),
                    DecoderResult::OutputFull => input = &input[read..],
                }
            }
        }
        Ok(bytes.into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection(label: &str) -> Encoding {
        *Encoding::CATALOG
            .iter()
            .find(|e| e.label() == label)
            .unwrap()
    }

    #[test]
    fn selected_code_pages_preserve_characters_and_exact_bytes() {
        let fixtures: &[(&str, &[u8], &str)] = &[
            ("Big5", b"\xa4\xa4", "中"),
            ("EUC-JP", b"\xa4\xa2", "あ"),
            ("EUC-KR", b"\xb0\xa1", "가"),
            ("GBK", b"\xd6\xd0", "中"),
            ("IBM866", b"\x80", "А"),
            ("ISO-2022-JP", b"\x1b$B$\"\x1b(B\r\n", "あ\r\n"),
            ("ISO-8859-1", b"\x80", "\u{80}"),
            ("ISO-8859-10", b"\xa1", "Ą"),
            ("ISO-8859-13", b"\xc0", "Ą"),
            ("ISO-8859-14", b"\xa1", "Ḃ"),
            ("ISO-8859-15", b"\xa4", "€"),
            ("ISO-8859-16", b"\xa1", "Ą"),
            ("ISO-8859-2", b"\xa1", "Ą"),
            ("ISO-8859-3", b"\xa1", "Ħ"),
            ("ISO-8859-4", b"\xa1", "Ą"),
            ("ISO-8859-5", b"\xb0", "А"),
            ("ISO-8859-6", b"\xc7", "ا"),
            ("ISO-8859-7", b"\xc1", "Α"),
            ("ISO-8859-8", b"\xe0", "א"),
            ("ISO-8859-8-I", b"\xe0", "א"),
            ("KOI8-R", b"\xc1", "а"),
            ("KOI8-U", b"\xa4", "є"),
            ("Shift_JIS", b"\x82\xa0", "あ"),
            ("UTF-16 BE", b"\xfe\xff\x30\x42", "あ"),
            ("UTF-16 LE", b"\x42\x30", "あ"),
            ("UTF-8", b"\xef\xbb\xbf\xef\xbf\xbd", "\u{fffd}"),
            ("gb18030", b"\x90\x30\x81\x30", "\u{10000}"),
            ("macintosh", b"\x80", "Ä"),
            ("windows-1250", b"\x8a", "Š"),
            ("windows-1251", b"\xc0", "А"),
            ("windows-1252", b"\x80", "€"),
            ("windows-1253", b"\xc1", "Α"),
            ("windows-1254", b"\xd0", "Ğ"),
            ("windows-1255", b"\xe0", "א"),
            ("windows-1256", b"\xc7", "ا"),
            ("windows-1257", b"\xc0", "Ą"),
            ("windows-1258", b"\xd0\xe3\xec\n", "Đă\u{301}\n"),
            ("windows-874", b"\xa1", "ก"),
            ("x-mac-cyrillic", b"\x80", "А"),
        ];
        for &(label, bytes, expected) in fixtures {
            let (encoding, text) = Encoding::decode(bytes, Some(selection(label))).unwrap();
            assert_eq!(text, expected, "{label}");
            assert_eq!(encoding.encode(&text).unwrap(), bytes, "{label}");
        }
    }

    #[test]
    fn malformed_text_and_non_reversible_edits_never_turn_into_replacements() {
        let sjis = selection("Shift_JIS");
        assert_eq!(Encoding::decode(b"\x82\xa0", None), Err(Error::Decode));
        assert_eq!(Encoding::decode(b"\x82", Some(sjis)), Err(Error::Decode));
        assert_eq!(sjis.encode("¥"), Err(Error::Encode));
        assert_eq!(selection("windows-1252").encode("日本"), Err(Error::Encode));
        assert_eq!(Encoding::Latin1.encode("€"), Err(Error::Encode));
    }

    #[test]
    fn alternate_byte_sequences_are_readable_but_must_not_be_canonicalized() {
        let sjis = selection("Shift_JIS");
        let (alternate, text) = Encoding::decode(b"\x87\x90", Some(sjis)).unwrap();
        assert_eq!(text, "≒");
        assert!(alternate.requires_original_bytes());
        assert_eq!(alternate.encode("≒!"), Err(Error::Encode));
        let (canonical, text) = Encoding::decode(b"\x81\xe0", Some(alternate)).unwrap();
        assert_eq!(text, "≒");
        assert_eq!(canonical.encode("≒!").unwrap(), b"\x81\xe0!");
    }

    #[test]
    fn stateful_encoding_keeps_shift_state_across_validation_blocks() {
        let mut bytes = b"\x1b$B".to_vec();
        bytes.extend(b"$\"".repeat(5000));
        bytes.extend_from_slice(b"\x1b(B");
        let selected = selection("ISO-2022-JP");
        let (encoding, text) = Encoding::decode(&bytes, Some(selected)).unwrap();
        assert_eq!(text, "あ".repeat(5000));
        assert_eq!(encoding.encode(&text).unwrap(), bytes);
    }

    #[test]
    fn byte_detection_distinguishes_mixed_script_utf16_from_binary() {
        for bytes in [b"A\0\x42\x30\n\0", b"\0A\x30\x42\0\n"] {
            let (encoding, text) = Encoding::decode(bytes, None).unwrap();
            assert_eq!(text, "Aあ\n");
            assert_eq!(encoding.encode(&text).unwrap(), bytes);
        }
        assert_eq!(Encoding::decode(b"\x01\0\x02\0", None), Err(Error::Binary));
        assert_eq!(
            Encoding::decode(b"\xff\xd8\xff\xe0", Some(Encoding::Latin1)),
            Err(Error::Binary)
        );
    }
}
