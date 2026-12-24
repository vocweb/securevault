use std::{io, path::Path};

#[cfg(target_os = "macos")]
pub(super) fn trash(path: &Path) -> io::Result<()> {
    use objc2_foundation::{NSFileManager, NSURL};
    let url = NSURL::from_file_path(path).ok_or(io::ErrorKind::InvalidInput)?;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| io::Error::other(e.to_string()))
}

#[cfg(target_os = "linux")]
pub(super) fn trash(path: &Path) -> io::Result<()> {
    use std::ffi::{CString, c_char, c_void};
    use std::os::unix::ffi::OsStrExt;
    #[link(name = "libgio-2.0.so.0", kind = "dylib", modifiers = "+verbatim")]
    unsafe extern "C" {
        fn g_file_new_for_path(path: *const c_char) -> *mut c_void;
        fn g_file_trash(file: *mut c_void, cancel: *mut c_void, error: *mut *mut c_void) -> i32;
    }
    #[link(name = "libgobject-2.0.so.0", kind = "dylib", modifiers = "+verbatim")]
    unsafe extern "C" {
        fn g_object_unref(object: *mut c_void);
    }
    let path = CString::new(path.as_os_str().as_bytes())?;
    // ゴミ箱が使えない場合に削除へ切り替えない。
    // Không chuyển sang xoá khi hệ thống không có thùng rác.
    unsafe {
        let file = g_file_new_for_path(path.as_ptr());
        if file.is_null() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let ok = g_file_trash(file, std::ptr::null_mut(), std::ptr::null_mut());
        g_object_unref(file);
        if ok == 0 {
            return Err(io::ErrorKind::Unsupported.into());
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn trash(path: &Path) -> io::Result<()> {
    use windows::{
        Win32::{System::Com::*, UI::Shell::*},
        core::HSTRING,
    };
    let name = HSTRING::from(path.as_os_str());
    // シェルの COM オブジェクトを専用 STA 内だけで使う。
    // Chỉ dùng đối tượng COM của Shell trong luồng STA riêng.
    std::thread::spawn(move || unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(io::Error::other)?;
        let run = || -> windows::core::Result<bool> {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            op.SetOperationFlags(FOFX_RECYCLEONDELETE | FOF_ALLOWUNDO | FOF_NO_UI)?;
            let item: IShellItem = SHCreateItemFromParsingName(&name, None)?;
            op.DeleteItem(&item, None)?;
            op.PerformOperations()?;
            Ok(!op.GetAnyOperationsAborted()?.as_bool())
        };
        let result = run();
        CoUninitialize();
        if result.map_err(io::Error::other)? {
            Ok(())
        } else {
            Err(io::ErrorKind::Interrupted.into())
        }
    })
    .join()
    .map_err(|_| io::Error::from(io::ErrorKind::Other))?
}
