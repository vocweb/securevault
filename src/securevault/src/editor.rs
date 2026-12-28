use std::io;
use std::path::{Path, PathBuf};

#[cfg(windows)]
pub(crate) fn handle_id(handle: &std::fs::File) -> io::Result<(u64, u64)> {
    use std::io::ErrorKind;
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    struct FileInfo {
        attributes: u32,
        times: [u32; 6],
        volume: u32,
        size: [u32; 2],
        links: u32,
        index_high: u32,
        index_low: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(handle: *mut std::ffi::c_void, info: *mut FileInfo) -> i32;
    }
    // 同じパスに別の項目が作られても、切り取った対象と取り違えない。
    // Kiểm tra định danh để không di chuyển nhầm mục mới ở cùng đường dẫn.
    let mut info = std::mem::MaybeUninit::uninit();
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let info = unsafe { info.assume_init() };
    let index = u64::from(info.index_high) << 32 | u64::from(info.index_low);
    if index == 0 {
        return Err(ErrorKind::Unsupported.into());
    }
    Ok((u64::from(info.volume), index))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileId(Option<(u64, u64)>);

impl FileId {
    #[cfg(unix)]
    pub fn from_metadata(meta: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self(Some((meta.dev(), meta.ino())))
    }

    pub fn from_file(file: &std::fs::File) -> io::Result<Self> {
        #[cfg(unix)]
        let id = Self::from_metadata(&file.metadata()?);
        #[cfg(windows)]
        let id = Self(Some(handle_id(file)?));
        Ok(id)
    }

    pub fn from_path(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            Ok(Self::from_metadata(&path.metadata()?))
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // 読み取り権限やファイル名ではなく、ディレクトリを含む実体の識別子を取得する。
            // Lấy định danh thực kể cả thư mục, không phụ thuộc quyền đọc nội dung hoặc tên.
            let file = std::fs::OpenOptions::new()
                .access_mode(0)
                .custom_flags(0x0200_0000)
                .open(path)?;
            Self::from_file(&file)
        }
    }

    pub fn matches(self, original: Option<&Path>, path: &Path, candidate: Self) -> bool {
        let Some(original) = original else {
            return false;
        };
        // 最初の名前が別のファイルに差し替わった場合、古いリンクと編集内容を共有しない。
        // Không chia sẻ bản sửa với liên kết cũ nếu tên đầu tiên đã trỏ sang tệp khác.
        original == path
            || (self.0.is_some()
                && self == candidate
                && Self::from_path(original).is_ok_and(|id| id == self))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewId(u64);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    Regular,
    Preview,
}

struct View {
    id: ViewId,
    pane: usize,
    mode: OpenMode,
}

struct Document<T> {
    path: Option<PathBuf>,
    id: FileId,
    content: T,
    pinned: bool,
    views: Vec<View>,
}

impl<T> Document<T> {
    fn pin(&mut self) {
        self.pinned = true;
        for view in &mut self.views {
            view.mode = OpenMode::Regular;
        }
    }
}

pub struct Tabs<T> {
    documents: Vec<Document<T>>,
    next: u64,
}

impl<T> Default for Tabs<T> {
    fn default() -> Self {
        Self {
            documents: Vec::new(),
            next: 0,
        }
    }
}

impl<T> Tabs<T> {
    fn view(&mut self, pane: usize, mode: OpenMode) -> View {
        self.next += 1;
        View {
            id: ViewId(self.next),
            pane,
            mode,
        }
    }

    pub fn new_text(&mut self, pane: usize, content: T) -> ViewId {
        let view = self.view(pane, OpenMode::Regular);
        let id = view.id;
        self.documents.push(Document {
            path: None,
            id: FileId::default(),
            content,
            pinned: true,
            views: vec![view],
        });
        id
    }

    pub fn open(
        &mut self,
        pane: usize,
        path: &Path,
        mode: OpenMode,
        load: impl FnOnce(&Path) -> io::Result<T>,
    ) -> io::Result<ViewId> {
        let path = path.canonicalize()?;
        let id = FileId::from_path(&path)?;
        let index = self
            .documents
            .iter()
            .position(|doc| doc.id.matches(doc.path.as_deref(), &path, id));
        let target = if let Some(index) = index {
            let doc = &mut self.documents[index];
            if let Some(view) = doc.views.iter_mut().find(|v| v.pane == pane) {
                if mode == OpenMode::Regular {
                    view.mode = mode;
                }
                return Ok(view.id);
            }
            index
        } else {
            let content = load(&path)?;
            self.documents.push(Document {
                path: Some(path),
                id,
                content,
                pinned: false,
                views: Vec::new(),
            });
            self.documents.len() - 1
        };
        let mode = if self.documents[target].pinned {
            OpenMode::Regular
        } else {
            mode
        };
        let view = self.view(pane, mode);
        let id = view.id;
        self.documents[target].views.push(view);
        if mode == OpenMode::Preview {
            self.documents.retain_mut(|doc| {
                doc.views
                    .retain(|v| v.pane != pane || v.mode != OpenMode::Preview || v.id == id);
                !doc.views.is_empty()
            });
        }
        Ok(id)
    }

    fn index(&self, id: ViewId) -> Option<usize> {
        self.documents
            .iter()
            .position(|doc| doc.views.iter().any(|v| v.id == id))
    }

    pub fn contains(&self, id: ViewId) -> bool {
        self.index(id).is_some()
    }

    pub fn text(&self, id: ViewId) -> &T {
        &self.documents[self.index(id).expect("closed view")].content
    }

    pub fn path(&self, id: ViewId) -> Option<&Path> {
        self.documents[self.index(id).expect("closed view")]
            .path
            .as_deref()
    }

    pub fn edit(&mut self, id: ViewId, change: impl FnOnce(&mut T)) {
        let index = self.index(id).expect("closed view");
        let doc = &mut self.documents[index];
        change(&mut doc.content);
        doc.pin();
    }

    pub fn close(&mut self, id: ViewId, dirty: bool) -> bool {
        let Some(index) = self.index(id) else {
            return true;
        };
        let doc = &mut self.documents[index];
        if dirty {
            doc.pin();
            if doc.views.len() == 1 {
                return false;
            }
        }
        if doc.views.len() == 1 {
            self.documents.remove(index);
        } else {
            doc.views.retain(|v| v.id != id);
        }
        true
    }
}
