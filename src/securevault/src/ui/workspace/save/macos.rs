use super::*;
use block2::RcBlock;
use objc2::{MainThreadMarker, class, msg_send, rc::Retained};
use objc2_app_kit::{
    NSAlert, NSAlertStyle, NSButtonCell, NSModalResponseOK, NSSavePanel, NSView, NSWindow,
};
use objc2_foundation::{NSString, NSURL};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::Cell,
    rc::Rc,
    task::{Poll, Waker},
};

fn parent(w: &Window) -> Option<Retained<NSWindow>> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(w).ok()?.as_raw() else {
        return None;
    };
    // GPUI の借用中だけビューを参照し、シートにはウィンドウの強参照を渡す。
    // Chỉ mượn view khi GPUI còn giữ cửa sổ, giữ tham chiếu mạnh cho sheet.
    unsafe { handle.ns_view.cast::<NSView>().as_ref().window() }
}

fn completion<T: 'static>() -> (impl Fn(T) + 'static, impl Future<Output = T> + 'static) {
    let value = Rc::new(Cell::new(None));
    let waker = Rc::new(Cell::new(None::<Waker>));
    let (result, waiting) = (value.clone(), waker.clone());
    (
        move |v| {
            value.set(Some(v));
            if let Some(w) = waker.take() {
                w.wake();
            }
        },
        std::future::poll_fn(move |cx| {
            if let Some(v) = result.take() {
                Poll::Ready(v)
            } else {
                waiting.set(Some(cx.waker().clone()));
                Poll::Pending
            }
        }),
    )
}

pub(super) fn alert(
    w: &Window,
    cx: &App,
    level: PromptLevel,
    title: &str,
    detail: &str,
    keys: &[&str],
) -> Option<impl Future<Output = Option<usize>> + use<>> {
    let alert = NSAlert::new(MainThreadMarker::new()?);
    let parent = parent(w)?;
    alert.setAlertStyle(match level {
        PromptLevel::Info => NSAlertStyle::Informational,
        PromptLevel::Warning => NSAlertStyle::Warning,
        PromptLevel::Critical => NSAlertStyle::Critical,
    });
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(detail));
    let mut order: Vec<_> = (0..keys.len()).collect();
    if keys.len() == 3 && keys[0] == "cancel" {
        order.rotate_left(1);
    }
    let mut escape = None;
    for i in order {
        let key = keys[i];
        let button = alert.addButtonWithTitle(&NSString::from_str(tr(cx, key)));
        button.setTag(i as isize);
        button.setHasDestructiveAction(matches!(
            key,
            "p04_btn_discard" | "p04_btn_discard_all" | "p04_overwrite" | "p04_reload"
        ));
        let shortcut = if i == 0 {
            "\r"
        } else if key == "cancel" {
            "\u{1b}"
        } else {
            ""
        };
        button.setKeyEquivalent(&NSString::from_str(shortcut));
        if i == 0 {
            let cell = button.cell()?.downcast::<NSButtonCell>().ok()?;
            alert.window().setDefaultButtonCell(Some(&cell));
            alert.window().setInitialFirstResponder(Some(&button));
        }
        if i == 0 && matches!(key, "cancel" | "p04_btn_ok") {
            escape = Some(button);
        }
    }
    let (send, wait) = completion();
    // AppKit はボタンに一つのキーしか割り当てられないため、このシートの Escape だけを補う。
    // AppKit chỉ gán một phím cho mỗi nút nên chỉ xử lý thêm Escape trong sheet này.
    let monitor = if let Some(button) = escape {
        use objc2_app_kit::{NSEvent, NSEventMask};
        let sheet = alert.window();
        let handler = RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| {
            // AppKit が渡した有効なイベントをそのまま返すか、処理済みなら null を返す。
            // Trả lại chính sự kiện hợp lệ từ AppKit hoặc null nếu đã xử lý.
            let key = unsafe { event.as_ref() };
            if key.keyCode() == 53 && key.windowNumber() == sheet.windowNumber() {
                unsafe { button.performClick(None) };
                std::ptr::null_mut()
            } else {
                event.as_ptr()
            }
        });
        unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
        }
    } else {
        None
    };
    let done = RcBlock::new(move |answer: isize| {
        if let Some(token) = &monitor {
            unsafe { objc2_app_kit::NSEvent::removeMonitor(token) };
        }
        send(usize::try_from(answer).ok());
    });
    alert.beginSheetModalForWindow_completionHandler(&parent, Some(&done));
    Some(wait)
}

pub(super) fn save_panel(
    w: &Window,
    dir: &Path,
    name: &str,
    message: &str,
) -> Option<impl Future<Output = Option<PathBuf>> + use<>> {
    let _main = MainThreadMarker::new()?;
    let parent = parent(w)?;
    // AppKit はパネルを作れない場合に nil を返すため、非 null のバインディングを使わない。
    // AppKit có thể trả nil nên không dùng hàm liên kết giả định luôn có panel.
    let panel: Option<Retained<NSSavePanel>> = unsafe { msg_send![class!(NSSavePanel), savePanel] };
    let panel = panel?;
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
        send(path);
    });
    panel.beginSheetModalForWindow_completionHandler(&parent, &done);
    Some(wait)
}

pub(super) fn encoding(
    w: &Window,
    cx: &App,
    current: Encoding,
) -> Option<impl Future<Output = Option<Encoding>> + use<>> {
    let main = MainThreadMarker::new()?;
    let parent = parent(w)?;
    let alert = NSAlert::new(main);
    alert.setMessageText(&NSString::from_str(tr(cx, "mi_reopen_enc")));
    let picker = objc2_app_kit::NSPopUpButton::new(main);
    let catalog = Encoding::CATALOG;
    for enc in catalog {
        picker.addItemWithTitle(&NSString::from_str(enc.label()));
    }
    // BOM 付き UTF-8 の専用項目はないため、先頭項目ではなく UTF-8 を選ぶ。
    // UTF-8 có BOM dùng chung mục UTF-8, không lấy mục đầu của danh sách.
    let selected = if current == Encoding::Utf8Bom {
        Encoding::Utf8
    } else {
        current
    };
    picker.selectItemAtIndex(catalog.iter().position(|e| e.label() == selected.label())? as isize);
    picker.sizeToFit();
    alert.setAccessoryView(Some(&picker));
    alert
        .addButtonWithTitle(&NSString::from_str(tr(cx, "p04_reopen")))
        .setTag(1);
    let cancel = alert.addButtonWithTitle(&NSString::from_str(tr(cx, "cancel")));
    cancel.setTag(0);
    cancel.setKeyEquivalent(&NSString::from_str("\u{1b}"));
    let (send, wait) = completion();
    let done = RcBlock::new(move |answer: isize| {
        let choice = catalog.get(picker.indexOfSelectedItem() as usize).copied();
        send(if answer == 1 { choice } else { None });
    });
    alert.beginSheetModalForWindow_completionHandler(&parent, Some(&done));
    Some(wait)
}
