use super::*;
use block2::RcBlock;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, class, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{NSModalResponseOK, NSOpenSavePanelDelegate, NSSavePanel, NSView, NSWindow};
use objc2_foundation::{NSString, NSURL, NSURLVolumeNameKey};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::os::unix::fs::MetadataExt;

pub(super) fn volume_name(path: &Path) -> Option<String> {
    // リンク先に書き込み、新規ファイルでは親ディレクトリだけが存在する。
    // Ghi vào đích của liên kết, còn với tệp mới thì chỉ thư mục cha tồn tại.
    let resolved = path.canonicalize().ok();
    let parent = resolved.as_deref().unwrap_or(path).parent()?;
    let url = NSURL::from_directory_path(parent)?;
    let mut value = None;
    // このキーの値は NSString で、出力先は保持されたオブジェクトを受け取る。
    // Khoá này trả về NSString, biến đầu ra giữ tham chiếu đến đối tượng.
    unsafe { url.getResourceValue_forKey_error(&mut value, NSURLVolumeNameKey) }.ok()?;
    Some(value?.downcast::<NSString>().ok()?.to_string())
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Version {
    pub(super) parent: FileId,
    pub(super) file: Option<FileVersion>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct FileVersion {
    file: FileId,
    changed: (i64, i64),
    entry: FileId,
}

impl Version {
    pub(super) fn read(path: &Path) -> Option<Self> {
        let parent = FileId::from_metadata(&path.parent()?.metadata().ok()?);
        let file = match path.symlink_metadata() {
            Ok(entry) => {
                let meta = path.metadata().ok()?;
                let entry = FileId::from_metadata(&entry);
                Some(FileVersion {
                    entry,
                    file: FileId::from_metadata(&meta),
                    changed: (meta.ctime(), meta.ctime_nsec()),
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return None,
        };
        Some(Self { parent, file })
    }
}

type Snapshot = Cell<Option<(PathBuf, Version)>>;
define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Snapshot]
    struct SaveDelegate;

    unsafe impl NSObjectProtocol for SaveDelegate {}
    unsafe impl NSOpenSavePanelDelegate for SaveDelegate {
        // 置換確認の直前に記録し、パネルを開く前後の変更を区別する。
        // Ghi nhận ngay trước khi hỏi Replace để không hỏi lại nếu đích đổi trước khi chọn.
        #[unsafe(method_id(panel:userEnteredFilename:confirmed:))]
        unsafe fn panel_user_entered_filename_confirmed(
            &self,
            sender: &AnyObject,
            filename: &NSString,
            confirmed: bool,
        ) -> Option<Retained<NSString>> {
            if confirmed {
                let version = sender
                    .downcast_ref::<NSSavePanel>()
                    .and_then(|panel| panel.directoryURL())
                    .and_then(|url| url.to_file_path())
                    .and_then(|dir| {
                        let version = Version::read(&dir.join(filename.to_string()))?;
                        Some((dir.canonicalize().ok()?, version))
                    });
                self.ivars().set(version);
            }
            Some(filename.into())
        }
    }
);

fn parent(w: &Window) -> Option<Retained<NSWindow>> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(w).ok()?.as_raw() else {
        return None;
    };
    // GPUI の借用中だけビューを参照し、シートにはウィンドウの強参照を渡す。
    // Chỉ mượn view khi GPUI còn giữ cửa sổ, giữ tham chiếu mạnh cho sheet.
    unsafe { handle.ns_view.cast::<NSView>().as_ref().window() }
}

type Selection = (PathBuf, Version);

pub(super) fn save_panel(
    w: &Window,
    dir: &Path,
    name: &str,
    message: &str,
) -> Option<impl Future<Output = Option<Selection>> + use<>> {
    let main = MainThreadMarker::new()?;
    let parent = parent(w)?;
    // AppKit はパネルを作れない場合に nil を返すため、非 null のバインディングを使わない。
    // AppKit có thể trả nil nên không dùng hàm liên kết giả định luôn có panel.
    let panel: Option<Retained<NSSavePanel>> = unsafe { msg_send![class!(NSSavePanel), savePanel] };
    let panel = panel?;
    let allocated = SaveDelegate::alloc(main).set_ivars(Cell::new(None));
    let delegate: Retained<SaveDelegate> = unsafe { msg_send![super(allocated), init] };
    // delegate は弱参照なので完了ブロックまで保持する。
    // Panel chỉ giữ tham chiếu yếu, nên giữ delegate đến khi nhận kết quả.
    unsafe { panel.setDelegate(Some(ProtocolObject::from_ref(&*delegate))) };
    panel.setDirectoryURL(NSURL::from_directory_path(dir).as_deref());
    panel.setNameFieldStringValue(&NSString::from_str(name));
    panel.setMessage(Some(&NSString::from_str(message)));
    let (send, wait) = completion();
    let selected = panel.clone();
    let done = RcBlock::new(move |answer: isize| {
        let path = if answer == NSModalResponseOK {
            selected
                .URL()
                .filter(|u| u.isFileURL())
                .and_then(|u| u.to_file_path())
        } else {
            None
        };
        // AppKit が移動先を追跡しても、選択時の場所と一致しなければ保存しない。
        // AppKit có thể đi theo thư mục đã chuyển, nên phải kiểm cả vị trí đã chọn.
        send(path.and_then(|path| {
            let (directory, version) = delegate.ivars().take()?;
            (path.parent()?.canonicalize().ok()? == directory).then_some((path, version))
        }));
    });
    panel.beginSheetModalForWindow_completionHandler(&parent, &done);
    Some(wait)
}
