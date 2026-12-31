#![cfg_attr(windows, windows_subsystem = "windows")]

use gpui_kit::*;
mod ui;

fn main() -> std::io::Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--update-probe")) {
        if std::env::args_os().len() != 2 {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        println!("{}", securevault::update::install::probe_json());
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--update-recovery")) {
        if std::env::args_os().len() != 2 {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        ui::update::standalone(None);
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--install-update")) {
        if std::env::args_os().len() != 3 {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        ui::update::standalone(std::env::args_os().nth(2).map(std::path::PathBuf::from));
        return Ok(());
    }
    let config = securevault::paths::config_file()
        .filter(|file| file.is_absolute())
        .ok_or(std::io::ErrorKind::NotFound)?;
    if securevault::update::install::startup_preflight(config.parent().unwrap()).is_err() {
        ui::update::standalone(None);
        return Ok(());
    }
    let running = securevault::local::installation::start(&config.with_file_name("drafts"))?;
    let first = running.first;
    let mut inputs = std::env::args_os().skip(1).map(std::path::PathBuf::from);
    let mut path = inputs.next();
    let resume = path.is_none();
    let mut deferred = None;
    if let Some(input) = path.take() {
        match input.canonicalize() {
            Ok(resolved) => path = Some(resolved),
            Err(_) => deferred = Some(input),
        }
    }
    let folder = path.take_if(|p| p.is_dir());
    let text = match path.as_deref().map(ui::Workspace::read_text).transpose() {
        Ok(text) => text.unwrap_or_default(),
        Err(_) => {
            deferred = path.take();
            Default::default()
        }
    };
    let remaining: Vec<_> = deferred.into_iter().chain(inputs).collect();
    application().with_assets(assets::Assets).run(move |cx| {
        init(cx);
        ui::init_preferences(cx);
        register_handoff(Some(running), cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                ui::update::last_window_closed(cx);
            }
        })
        .detach();
        let pending = open_window(ui::workspace_options(cx), cx, move |window, cx| {
            cx.activate(true);
            window.activate_window();
            cx.new(|cx| {
                let mut workspace = ui::Workspace::new(path, text, folder, window, cx);
                workspace.recover_drafts(resume, first, window, cx);
                if !remaining.is_empty() {
                    workspace.open_paths(remaining, false, window, cx);
                }
                workspace
            })
        });
        cx.spawn(async move |cx| {
            if let Err(error) = pending.await {
                eprintln!("{error}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}
pub(crate) fn register_handoff(
    mut running: Option<securevault::local::installation::Running>,
    cx: &mut App,
) {
    // macOS の terminate は run から戻らないため、確定済みの終了処理を公式フックで引き渡す。
    // Hook thoát chính thức bảo đảm bàn giao dù terminate trên macOS không trả về từ run.
    cx.on_app_quit(move |_| {
        drop(running.take());
        if let Err(error) = handoff() {
            eprintln!("{error}");
        }
        async {}
    })
    .detach();
}

fn handoff() -> std::io::Result<()> {
    if let Some(intent) = ui::update::take_exit() {
        let issuer = std::env::current_exe()?;
        let result = match &intent {
            ui::update::ExitIntent::Install(request) => {
                securevault::update::install::spawn_helper(request)
            }
            ui::update::ExitIntent::Recover(config) => {
                securevault::update::install::spawn_recovery(config)
            }
        };
        if result.is_err() {
            if let ui::update::ExitIntent::Install(request) = &intent {
                let _ = securevault::update::install::cancel_prepared(request);
            }
            std::process::Command::new(issuer)
                .arg("--update-recovery")
                .spawn()?;
            return Err(std::io::ErrorKind::Other.into());
        }
    }
    Ok(())
}
