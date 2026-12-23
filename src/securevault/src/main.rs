#![cfg_attr(windows, windows_subsystem = "windows")]

use gpui_kit::*;
mod ui;

fn main() -> std::io::Result<()> {
    let config = ui::config_file()
        .filter(|file| file.is_absolute())
        .ok_or(std::io::ErrorKind::NotFound)?;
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
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let pending = open_window(
            ui::window_options(1280., 800., cx),
            cx,
            move |window, cx| {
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
            },
        );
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
