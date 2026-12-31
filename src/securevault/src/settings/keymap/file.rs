use crate::local::{Error, Target};
use std::{fs, io::ErrorKind, path::Path};

pub fn read(path: &Path) -> Result<Option<String>, Error> {
    match Target::read(path) {
        Ok(target) => target
            .settings_bytes()?
            .map(|bytes| {
                std::str::from_utf8(bytes)
                    .map(str::to_owned)
                    .map_err(|_| Error::Decode)
            })
            .transpose(),
        Err(Error::Io(ErrorKind::NotFound)) => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn save(path: &Path, expected: Option<&str>, content: &str, reset: bool) -> Result<(), Error> {
    fs::create_dir_all(path.parent().ok_or(Error::Decode)?)?;
    let target = Target::read(path)?;
    let previous = target.settings_bytes()?;
    if previous != expected.map(str::as_bytes) {
        return Err(Error::Occupied);
    }
    // 元のファイルを空にする前に、バックアップを安全に確定する。
    // Ghi xong bản sao lưu an toàn trước khi làm trống tệp gốc.
    if reset {
        let backup = Target::read(&path.with_extension("json.bak"))?;
        let saved = backup.settings_bytes()?;
        if saved.is_none() || previous.is_some_and(|bytes| bytes != b"[]") {
            backup.save_settings(previous.unwrap_or(b"[]").to_vec())?;
        }
    }
    target.save_settings(content.as_bytes().to_vec())
}
