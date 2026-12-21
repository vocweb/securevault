use super::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Latin1,
}

impl Encoding {
    fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf8Bom => b"\xef\xbb\xbf",
            Self::Utf16Le => b"\xff\xfe",
            Self::Utf16Be => b"\xfe\xff",
            Self::Utf8 | Self::Latin1 => &[],
        }
    }

    pub(super) fn detect(bytes: &[u8]) -> Self {
        [Self::Utf8Bom, Self::Utf16Le, Self::Utf16Be]
            .into_iter()
            .find(|encoding| bytes.starts_with(encoding.bom()))
            .unwrap_or(Self::Utf8)
    }

    pub(super) fn decode(self, bytes: &[u8]) -> Result<String, Error> {
        let body = bytes.strip_prefix(self.bom()).ok_or(Error::Decode)?;
        match self {
            Self::Utf16Le | Self::Utf16Be => {
                let (pairs, remainder) = body.as_chunks::<2>();
                if !remainder.is_empty() {
                    return Err(Error::Decode);
                }
                let units = pairs.iter().map(|&pair| match self {
                    Self::Utf16Le => u16::from_le_bytes(pair),
                    _ => u16::from_be_bytes(pair),
                });
                char::decode_utf16(units)
                    .collect::<Result<String, _>>()
                    .map_err(|_| Error::Decode)
            }
            _ if body.contains(&0) => Err(Error::Binary),
            Self::Latin1 => Ok(body.iter().copied().map(char::from).collect()),
            Self::Utf8 | Self::Utf8Bom => std::str::from_utf8(body)
                .map(str::to_owned)
                .map_err(|_| Error::Decode),
        }
    }

    pub(super) fn encode(self, text: &str) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::with_capacity(self.bom().len() + text.len());
        bytes.extend_from_slice(self.bom());
        match self {
            Self::Utf8 | Self::Utf8Bom => bytes.extend_from_slice(text.as_bytes()),
            Self::Utf16Le => bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes)),
            Self::Utf16Be => bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes)),
            Self::Latin1 => {
                for ch in text.chars() {
                    bytes.push(u8::try_from(ch).map_err(|_| Error::Encode)?);
                }
            }
        }
        Ok(bytes)
    }
}
