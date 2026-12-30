use gpui_kit::*;
use securevault::{
    appearance::Appearance,
    settings::{keymap, updates},
    update::*,
};
use std::collections::BTreeMap;

struct Preview {
    appearance: Appearance,
    dark: bool,
    labels: serde_json::Value,
    snapshot: UpdateSnapshot,
    automatic: bool,
    medium: FontWeight,
}
impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.appearance.palette(self.dark);
        let label = |key: &str| -> SharedString {
            self.labels[key]
                .as_str()
                .expect("public translation")
                .to_owned()
                .into()
        };
        div()
            .id("updates-preview")
            .size_full()
            .overflow_y_scroll()
            .bg(p.color("muted"))
            .child(keymap::about(p, label, |_, _, _| {}).child(updates::panel(
                p,
                label,
                &self.snapshot,
                self.automatic,
                self.medium,
                |action, _, _| println!("update-action:{action:?}"),
            )))
    }
}
fn release(line: ProductLine) -> Release {
    Release {
        product_line: line,
        version: semver::Version::parse("0.1.0-beta.3").unwrap(),
        updater_protocol: UPDATER_PROTOCOL,
        settings_schema: SETTINGS_SCHEMA,
        vault_format: None,
        targets: BTreeMap::new(),
    }
}
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |key: &str, default: &str| {
        args.windows(2)
            .find(|v| v[0] == key)
            .map(|v| v[1].clone())
            .unwrap_or_else(|| default.to_owned())
    };
    let dark = match value("--theme", "light").as_str() {
        "light" => false,
        "dark" => true,
        _ => panic!("--theme light|dark"),
    };
    let labels = serde_json::from_str(match value("--lang", "en").as_str() {
        "en" => include_str!("../assets/i18n/en.json"),
        "vi" => include_str!("../assets/i18n/vi.json"),
        _ => panic!("--lang en|vi"),
    })
    .unwrap();
    let preset = value("--status", "disabled");
    let mut snapshot = UpdateSnapshot {
        status: UpdateStatus::Disabled,
        selection: None,
        ready: None,
    };
    let offer = || UpdateSelection {
        same_line: UpdateOffer::Installable(release(ProductLine::R1)),
        transition: None,
    };
    snapshot.status = match preset.as_str() {
        "disabled" => UpdateStatus::Disabled,
        "checking" => UpdateStatus::Checking,
        "current" => {
            snapshot.selection = Some(UpdateSelection {
                same_line: UpdateOffer::Current,
                transition: None,
            });
            UpdateStatus::Idle
        }
        "available" => {
            snapshot.selection = Some(offer());
            UpdateStatus::Available
        }
        "downloading" => {
            snapshot.selection = Some(offer());
            UpdateStatus::Downloading {
                received: 42,
                total: 100,
            }
        }
        "ready" => {
            snapshot.selection = Some(offer());
            UpdateStatus::Ready
        }
        "upgrade" | "ready-upgrade" => {
            let mut selection = offer();
            selection.transition = Some(UpdateOffer::Installable(release(ProductLine::R2)));
            snapshot.selection = Some(selection);
            if preset == "ready-upgrade" {
                UpdateStatus::Ready
            } else {
                UpdateStatus::Available
            }
        }
        "manual" => {
            snapshot.selection = Some(UpdateSelection {
                same_line: UpdateOffer::ManualInstallerRequired(release(ProductLine::R1)),
                transition: None,
            });
            UpdateStatus::Available
        }
        "network-error" => UpdateStatus::Failed(UpdateError::Network),
        "verify-error" => UpdateStatus::Failed(UpdateError::Signature),
        "recovery" => UpdateStatus::Failed(UpdateError::RecoveryRequired),
        "installing" => UpdateStatus::Installing,
        _ => panic!("unknown --status preset"),
    };
    let automatic = args.iter().any(|a| a == "--automatic");
    application().with_assets(assets::Assets).run(move |cx| {
        init(cx);
        let appearance = Appearance::default();
        appearance.palette(dark).apply(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(980.), px(720.)),
                cx,
            ))),
            ..Default::default()
        };
        let pending = open_window(options, cx, move |window, cx| {
            cx.activate(true);
            window.activate_window();
            window.set_window_title("SecureVault Updates Preview");
            let medium = securevault::appearance::system_medium(cx);
            cx.new(|_| Preview {
                appearance,
                dark,
                labels,
                snapshot,
                automatic,
                medium,
            })
        });
        cx.spawn(async move |_| {
            pending.await.expect("native preview window");
            println!("updates-preview-ready");
        })
        .detach();
    });
}
