use gpui_kit::component::{
    Theme, ThemeMode,
    highlighter::{HighlightTheme, LanguageRegistry, SyntaxHighlighter},
    input::{Editor, EditorState, InputEditsEvent, Rope},
    text::markdown,
};
use gpui_kit::*;
use std::time::Duration;

const SOURCE: &str = "# Notes\n\n**Việt** [example](https://example.invalid/)\n\n> local\n\n- A\n- B\n\n| name | value |\n| --- | --- |\n| A | 1 |\n\n```sql\nSELECT 42;\n```\n\n```php\n<?php\nfunction hello() {\n    echo 'world';\n}\n?>\n```\n\n![local](local.svg)\n\n![missing](missing.png)\n\n![remote](https://example.invalid/a.png)\n\n<script>throw 1</script>\n";

fn syntax(language: &str, source: &str, token: &str) {
    let rope = Rope::from_str(source);
    let mut parser = SyntaxHighlighter::new(language);
    assert!(parser.update(None, &rope, None));
    assert!(parser.tree().is_some());
    let start = source.find(token).unwrap();
    let colors = [
        HighlightTheme::default_light(),
        HighlightTheme::default_dark(),
    ]
    .map(|theme| {
        let spans = parser.styles(&(0..source.len()), theme.as_ref());
        spans
            .iter()
            .find_map(|(range, style)| {
                (range.start == start && range.end == start + token.len())
                    .then_some(style.color)
                    .flatten()
            })
            .unwrap_or_else(|| {
                panic!(
                    "{language}: {token} not isolated: {:?}",
                    spans
                        .iter()
                        .filter(|(range, _)| range.contains(&start))
                        .collect::<Vec<_>>()
                )
            })
    });
    assert_ne!(colors[0], colors[1]);
    println!("OK: {language} / {token} (light, dark)");
}

struct Preview(Entity<EditorState>);

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let foreground = u32::from(Theme::global(cx).foreground.to_rgb()) >> 8;
        let icon = |name| {
            let bytes = assets::Assets.load(name).unwrap().unwrap();
            let svg = std::str::from_utf8(&bytes)
                .unwrap()
                .replace("currentColor", &format!("#{foreground:06x}"));
            std::sync::Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
        };
        let local = icon("icons/check.svg");
        let unavailable = icon("icons/circle-alert.svg");
        let preview = markdown(self.0.read(cx).value())
            .link(|_, _| None)
            .image_source(move |uri| match uri.as_ref() {
                "local.svg" => ImageSource::Image(local.clone()),
                _ => ImageSource::Image(unavailable.clone()),
            });
        div()
            .flex()
            .size_full()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(Editor::new(&self.0).h(relative(1.))),
            )
            .child(div().flex_1().min_w_0().h_full().child(preview))
    }
}

fn main() {
    application().with_assets(assets::Assets).run(|cx| {
        init(cx);
        syntax("sql", "SELECT 42;", "SELECT");
        syntax("markdown", SOURCE, "SELECT");
        syntax("markdown", SOURCE, "echo");
        syntax("php", "<html><h1><?php echo 'ok'; ?></h1></html>", "h1");
        assert!(
            LanguageRegistry::singleton()
                .language("absent-grammar")
                .is_none()
        );
        Theme::change(ThemeMode::Light, None, cx);
        let pending = open_window(WindowOptions::default(), cx, |window, cx| {
            let pane = cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("markdown")
                    .folding(true)
                    .default_value(SOURCE)
            });
            cx.new(|cx| {
                cx.subscribe(&pane, |_: &mut Preview, _, _: &InputEditsEvent, cx| {
                    cx.notify()
                })
                .detach();
                Preview(pane)
            })
        });
        cx.spawn(async move |cx| {
            let (window, view) = pending.await.unwrap();
            let pane = cx.update(|cx| view.read(cx).0.clone());
            println!("Window ready");
            cx.background_executor().timer(Duration::from_secs(2)).await;
            window
                .update(cx, |_, w, cx| {
                    pane.update(cx, |s, cx| {
                        let line = s
                            .fold_candidates()
                            .first()
                            .expect("Markdown fold")
                            .start_line;
                        assert!(s.set_folded(line, true, cx));
                        assert_eq!(s.value().as_ref(), SOURCE);
                        assert!(s.set_folded(line, false, cx));
                        let quote = SOURCE.find("'world'").unwrap();
                        s.set_selected_range(quote..quote + 1, cx);
                        s.replace("", w, cx);
                        assert_eq!(s.value().as_ref(), SOURCE.replacen('\'', "", 1));
                        s.set_selected_range(quote..quote, cx);
                        s.replace("'", w, cx);
                        s.set_selected_range(2..7, cx);
                        s.replace("Edited", w, cx);
                    });
                    Theme::change(ThemeMode::Dark, Some(w), cx);
                })
                .unwrap();
            cx.background_executor().timer(Duration::from_secs(2)).await;
            cx.update(|cx| {
                assert_eq!(
                    pane.read(cx).value().as_ref(),
                    SOURCE.replacen("Notes", "Edited", 1)
                );
                println!("OK: fold, unfold, unsaved edit, theme change");
                cx.quit();
            });
        })
        .detach();
    });
}
