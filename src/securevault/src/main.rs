use gpui_kit::*;
mod ui;

fn main() -> std::io::Result<()> {
    let mut path = std::env::args_os()
        .nth(1)
        .map(|path| std::fs::canonicalize(std::path::PathBuf::from(path)))
        .transpose()?;
    let folder = path.take_if(|p| p.is_dir());
    let mut deferred = None;
    let text = match path.as_deref().map(ui::Workspace::read_text).transpose() {
        Ok(text) => text.unwrap_or_default(),
        Err(_) => {
            deferred = path.take();
            Default::default()
        }
    };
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
                    if let Some(path) = deferred {
                        workspace.open_initial(path, window, cx);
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
