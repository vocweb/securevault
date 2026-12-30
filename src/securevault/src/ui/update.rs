use super::*;
use securevault::appearance::app_dialog::{Action, AppDialog, Dialog, Tone};
use securevault::settings::updates::UpdateAction;
use securevault::update::{self as core, install::*, *};
use std::sync::{Arc, Mutex};

pub(crate) enum ExitIntent {
    Install(InstallRequest),
    Recover(PathBuf),
}
static EXIT: Mutex<Option<ExitIntent>> = Mutex::new(None);
struct Updates {
    service: Result<Arc<UpdateService>, UpdateError>,
    snapshot: UpdateSnapshot,
    automatic: bool,
    preparing: bool,
    prepared: Option<InstallRequest>,
    generation: u64,
    installer_open: bool,
    confirmation: Option<Confirmation>,
    apply_failed: bool,
}
impl Global for Updates {}

pub(crate) fn init(cx: &mut App) {
    let service = config_file()
        .and_then(|p| p.parent().map(PathBuf::from))
        .ok_or(UpdateError::Scope)
        .and_then(|p| UpdateService::new(p, InstalledRelease::current()))
        .map(Arc::new);
    let automatic = config_file()
        .and_then(|p| UpdatePreferences::load(&p.with_file_name("updates.json")).ok())
        .is_some_and(|p| p.auto_update);
    let snapshot = match &service {
        Ok(s) => s.snapshot(),
        Err(e) => UpdateSnapshot {
            status: UpdateStatus::Failed(e.clone()),
            selection: None,
            ready: None,
        },
    };
    let events = service.as_ref().ok().map(|s| s.events());
    cx.set_global(Updates {
        service,
        snapshot,
        automatic,
        preparing: false,
        prepared: None,
        generation: 0,
        installer_open: false,
        confirmation: None,
        apply_failed: false,
    });
    cx.on_window_closed(|cx, _| {
        if cx
            .global::<Updates>()
            .confirmation
            .as_ref()
            .is_some_and(|m| !cx.windows().contains(&m.owner))
        {
            cx.global_mut::<Updates>().confirmation = None;
        }
    })
    .detach();
    if let Some(events) = events {
        cx.spawn(async move |cx| {
            while let Ok(snapshot) = events.recv().await {
                cx.update(|cx| {
                    cx.global_mut::<Updates>().snapshot = snapshot;
                    cx.refresh_windows();
                });
            }
        })
        .detach();
    }
}
pub(super) fn snapshot(cx: &App) -> UpdateSnapshot {
    cx.global::<Updates>().snapshot.clone()
}
pub(super) fn automatic(cx: &App) -> bool {
    cx.global::<Updates>().automatic
}
pub(crate) fn take_exit() -> Option<ExitIntent> {
    EXIT.lock().unwrap().take()
}
pub(super) fn frozen(cx: &App) -> bool {
    EXIT.lock().unwrap().is_some()
        || cx
            .try_global::<Updates>()
            .is_some_and(|u| u.prepared.is_some() || u.installer_open)
}
fn error(error: UpdateError, cx: &mut App) {
    cx.global_mut::<Updates>().snapshot.status = UpdateStatus::Failed(error);
    cx.refresh_windows();
}
pub(super) fn cancelled(cx: &mut App) {
    let Some(state) = cx.try_global::<Updates>() else {
        return;
    };
    let service = state.service.as_ref().ok().cloned();
    let pending = state.preparing;
    let request = cx.global_mut::<Updates>().prepared.take();
    cx.global_mut::<Updates>().generation += 1;
    if pending && request.is_none() {
        return;
    }
    cx.global_mut::<Updates>().preparing = false;
    cx.global_mut::<Updates>().installer_open = false;
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                let result = request.as_ref().map(cancel_prepared).transpose();
                if let Some(s) = service {
                    s.installation_cancelled();
                }
                result
            })
            .await;
        if let Err(e) = result {
            cx.update(|cx| error(e, cx));
        }
    })
    .detach();
}
pub(super) fn finish(cx: &mut App) {
    let request = cx
        .global_mut::<Updates>()
        .prepared
        .take()
        .expect("prepared update terminal");
    if let Ok(s) = &cx.global::<Updates>().service {
        s.mark_installing();
    }
    *EXIT.lock().unwrap() = Some(ExitIntent::Install(request));
    cx.quit();
}
pub(super) fn automatic_quit(_w: &mut Window, cx: &mut App) -> bool {
    let Some(state) = cx.try_global::<Updates>() else {
        return false;
    };
    if state.preparing || state.installer_open || state.prepared.is_some() {
        return true;
    }
    if state.apply_failed {
        return false;
    }
    if state
        .service
        .as_ref()
        .is_ok_and(|s| s.can_install_on_quit())
    {
        prepare(PrepareReason::Quit, cx);
        true
    } else {
        false
    }
}
pub(crate) fn last_window_closed(cx: &mut App) {
    if let Some(state) = cx.try_global::<Updates>() {
        if state.preparing || state.prepared.is_some() || state.installer_open {
            return;
        }
        if !state.apply_failed
            && state
                .service
                .as_ref()
                .is_ok_and(|s| s.can_install_on_quit())
        {
            prepare(PrepareReason::Quit, cx);
            return;
        }
    }
    cx.quit();
}
#[derive(Clone, Copy)]
enum PrepareReason {
    Explicit,
    Quit,
}
fn prepare(reason: PrepareReason, cx: &mut App) {
    if cx.global::<Updates>().preparing {
        return;
    }
    let service = match &cx.global::<Updates>().service {
        Ok(s) => s.clone(),
        Err(e) => {
            let e = e.clone();
            error(e, cx);
            return;
        }
    };
    cx.global_mut::<Updates>().preparing = true;
    let owners = Workspace::update_owners(cx);
    let generation = cx.global::<Updates>().generation;
    cx.spawn(async move |cx| {
        let result = async {
            let candidate = service.request_install().await?;
            let config = config_file().ok_or(UpdateError::Scope)?;
            cx.background_executor()
                .spawn(async move {
                    let intent = if candidate.product_line == PRODUCT_LINE {
                        InstallIntent::SameLine
                    } else {
                        InstallIntent::ToR2
                    };
                    prepare_install(
                        config.parent().ok_or(UpdateError::Scope)?,
                        &candidate,
                        intent,
                        true,
                    )
                })
                .await
        }
        .await;
        cx.update(|cx| {
            cx.global_mut::<Updates>().preparing = false;
            match result {
                Ok(request) => {
                    if cx.global::<Updates>().generation != generation
                        || Workspace::update_owners(cx) != owners
                    {
                        cx.global_mut::<Updates>().prepared = Some(request);
                        cancelled(cx);
                        return;
                    }
                    if request.intent == InstallIntent::ToR2 {
                        installer_window(None, true, Some(request), cx);
                    } else {
                        cx.global_mut::<Updates>().prepared = Some(request);
                        if !Workspace::begin_update(cx) {
                            cancelled(cx);
                        }
                    }
                }
                Err(e) => {
                    service.installation_cancelled();
                    error(e, cx);
                    if matches!(reason, PrepareReason::Quit) {
                        cx.global_mut::<Updates>().apply_failed = true;
                        Workspace::begin_quit(cx);
                    }
                }
            }
        });
    })
    .detach();
}

pub(super) fn dispatch(action: UpdateAction, w: &mut Window, cx: &mut App) {
    if cx.global::<Updates>().installer_open {
        return;
    }
    if cx.global::<Updates>().confirmation.is_some() {
        return;
    }
    if matches!(action, UpdateAction::Cancel) && (frozen(cx) || cx.global::<Updates>().preparing) {
        cancelled(cx);
        return;
    }
    if frozen(cx) || cx.global::<Updates>().preparing {
        return;
    }
    if matches!(action, UpdateAction::InstallLocal) {
        pick_local(cx);
        return;
    }
    let service = match &cx.global::<Updates>().service {
        Ok(s) => s.clone(),
        Err(e) => {
            let e = e.clone();
            error(e, cx);
            return;
        }
    };
    match action {
        UpdateAction::Restart => {
            let current = snapshot(cx);
            if current
                .ready
                .as_ref()
                .is_some_and(|c| c.product_line != PRODUCT_LINE)
            {
                let Some(UpdateOffer::Installable(release)) =
                    current.selection.and_then(|s| s.transition)
                else {
                    error(UpdateError::Incompatible, cx);
                    return;
                };
                if !service.transition_authorized(&release) {
                    transition_consent(service, release, w, cx, |_, _, cx| {
                        prepare(PrepareReason::Explicit, cx);
                    });
                    return;
                }
            }
            prepare(PrepareReason::Explicit, cx);
        }
        UpdateAction::Toggle(enabled) => {
            cx.spawn(async move |cx| {
                let s = service.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { s.set_automatic(enabled) })
                    .await;
                cx.update(|cx| match result {
                    Ok(()) => {
                        cx.global_mut::<Updates>().automatic = enabled;
                        cx.refresh_windows();
                    }
                    Err(e) => error(e, cx),
                });
            })
            .detach();
        }
        UpdateAction::Cancel => service.cancel_network(),
        UpdateAction::Check | UpdateAction::Retry => {
            if automatic(cx) {
                if let Err(e) = service.check(CheckMode::Automatic) {
                    error(e, cx);
                }
            } else {
                confirm(
                    "up_connect_t",
                    "up_connect_m",
                    "up_check",
                    w,
                    cx,
                    move |cx| {
                        service.authorize_manual_check();
                        if let Err(e) = service.check(CheckMode::Manual) {
                            error(e, cx);
                        }
                    },
                );
            }
        }
        UpdateAction::DownloadSame => {
            if let Some(UpdateSelection {
                same_line: UpdateOffer::Installable(r),
                ..
            }) = snapshot(cx).selection
            {
                if let Err(e) = service.download(r) {
                    error(e, cx);
                }
            }
        }
        UpdateAction::UpgradeR2 => {
            if let Some(UpdateOffer::Installable(release)) =
                snapshot(cx).selection.and_then(|s| s.transition)
            {
                transition_consent(service, release, w, cx, |service, release, cx| {
                    if let Err(error_value) = service.download(release) {
                        error(error_value, cx);
                    }
                });
            }
        }
        _ => {}
    }
}

fn transition_consent(
    service: Arc<UpdateService>,
    release: Release,
    w: &mut Window,
    cx: &mut App,
    action: impl FnOnce(Arc<UpdateService>, Release, &mut App) + 'static,
) {
    let challenge = match service.transition_challenge(&release) {
        Ok(challenge) => challenge,
        Err(value) => {
            error(value, cx);
            return;
        }
    };
    confirm(
        "up_upgrade",
        "up_upgrade_m",
        "up_upgrade",
        w,
        cx,
        move |cx| match service.authorize_transition(&release, challenge) {
            Ok(()) => action(service, release, cx),
            Err(value) => error(value, cx),
        },
    );
}
struct Confirmation {
    dialog: AppDialog,
    owner: AnyWindowHandle,
    title: &'static str,
    message: &'static str,
    accept: &'static str,
    action: Option<Box<dyn FnOnce(&mut App)>>,
}
pub(super) fn confirmation(w: &mut Window, cx: &mut App) -> Option<Div> {
    let model = cx.global::<Updates>().confirmation.as_ref()?;
    let owner = w.window_handle();
    if model.owner != owner {
        return None;
    }
    let identity = model.dialog.identity();
    Some(model.dialog.render(
        Dialog {
            title: tr(cx, model.title).into(),
            message: tr(cx, model.message).into(),
            tone: Tone::Warning,
            icon: icons::bytes("CircleAlert"),
            actions: vec![
                Action {
                    label: tr(cx, "cancel").into(),
                    destructive: false,
                },
                Action {
                    label: tr(cx, model.accept).into(),
                    destructive: false,
                },
            ],
            default: 0,
            cancel: 0,
        },
        None,
        palette(cx),
        w,
        move |index, w, cx| {
            if w.window_handle() != owner
                || cx
                    .global::<Updates>()
                    .confirmation
                    .as_ref()
                    .is_none_or(|m| m.owner != owner || m.dialog.identity() != identity)
            {
                return;
            }
            let mut model = cx.global_mut::<Updates>().confirmation.take().unwrap();
            if model.dialog.answer(w, cx) && index == 1 {
                if let Some(action) = model.action.take() {
                    action(cx);
                }
            }
            cx.refresh_windows();
        },
    ))
}
pub(super) fn dismiss_confirmation(w: &mut Window, cx: &mut App) {
    if cx
        .global::<Updates>()
        .confirmation
        .as_ref()
        .is_some_and(|m| m.owner == w.window_handle())
    {
        if let Some(mut model) = cx.global_mut::<Updates>().confirmation.take() {
            model.dialog.answer(w, cx);
        }
        cx.refresh_windows();
    }
}
fn confirm(
    title: &'static str,
    message: &'static str,
    accept: &'static str,
    w: &mut Window,
    cx: &mut App,
    action: impl FnOnce(&mut App) + 'static,
) {
    if cx.global::<Updates>().confirmation.is_some() {
        return;
    }
    let dialog = AppDialog::open(2, 0, w, cx);
    cx.global_mut::<Updates>().confirmation = Some(Confirmation {
        dialog,
        owner: w.window_handle(),
        title,
        message,
        accept,
        action: Some(Box::new(action)),
    });
    cx.refresh_windows();
}
fn pick_local(cx: &mut App) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(tr(cx, "up_local").into()),
    });
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = paths.await {
            if let Some(dir) = paths.first().and_then(|p| p.parent()) {
                let dir = dir.to_owned();
                cx.update(|cx| installer_window(Some(dir), true, None, cx));
            }
        }
    })
    .detach();
}

struct Installer {
    dialog: AppDialog,
    bundle: Option<PathBuf>,
    candidate: Option<StoredCandidate>,
    prepared: Option<InstallRequest>,
    busy: bool,
    failure: Option<UpdateError>,
    approved: bool,
    cancelled: bool,
    integrated: bool,
    drafts: Option<usize>,
    owners: Vec<EntityId>,
}
impl Installer {
    fn open_r1(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.spawn_in(w, async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let config = config_file().ok_or(UpdateError::Scope)?;
                    let identity = load_identity(config.parent().ok_or(UpdateError::Scope)?)?;
                    validate_identity(&identity)?;
                    std::process::Command::new(installed_executable(&identity))
                        .spawn()
                        .map_err(|_| UpdateError::Running)?;
                    Ok::<_, UpdateError>(())
                })
                .await;
            let _ = weak.update_in(cx, |s, w, cx| {
                s.busy = false;
                s.failure = Some(result.err().unwrap_or(UpdateError::Running));
                if s.cancelled {
                    s.cancel(w, cx);
                    return;
                }
                s.dialog = AppDialog::open(2, 0, w, cx);
                cx.notify();
            });
        })
        .detach();
    }
    fn cancel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            self.cancelled = true;
            return;
        }
        if let Some(request) = self.prepared.take() {
            self.busy = true;
            let retry = request.clone();
            cx.spawn_in(w, async move |weak, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { cancel_prepared(&request) })
                    .await;
                let _ = weak.update_in(cx, |s, w, cx| {
                    s.busy = false;
                    match result {
                        Ok(()) => {
                            if s.integrated {
                                cx.global_mut::<Updates>().installer_open = false;
                                if let Ok(service) = &cx.global::<Updates>().service {
                                    service.installation_cancelled();
                                }
                            }
                            w.remove_window();
                            if !s.integrated {
                                cx.quit();
                            }
                        }
                        Err(e) => {
                            s.prepared = Some(retry);
                            s.failure = Some(e);
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        } else {
            if self.integrated {
                cx.global_mut::<Updates>().installer_open = false;
                if let Ok(service) = &cx.global::<Updates>().service {
                    service.installation_cancelled();
                }
            }
            w.remove_window();
            if !self.integrated {
                cx.quit();
            }
        }
    }
    fn start(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let bundle = self.bundle.clone();
        let candidate = self.candidate.clone();
        let approved = self.approved;
        let integrated = self.integrated;
        cx.spawn_in(w, async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let config = config_file().ok_or(UpdateError::Scope)?;
                    let dir = config.parent().ok_or(UpdateError::Scope)?;
                    if integrated {
                        startup_preflight(dir)?;
                    } else {
                        let state = UpdateState::load(&dir.join("update-state.json"))?;
                        let identity = if let Some(transaction) = state.transaction {
                            Some(read_request(&transaction.join("request.json"))?.identity)
                        } else if dir
                            .join("installation.json")
                            .try_exists()
                            .map_err(|_| UpdateError::Scope)?
                        {
                            Some(load_identity(dir)?)
                        } else {
                            None
                        };
                        if let Some(identity) = identity {
                            let current = std::env::current_exe()
                                .map_err(|_| UpdateError::Scope)?
                                .canonicalize()
                                .map_err(|_| UpdateError::Scope)?;
                            if installed_executable(&identity)
                                .canonicalize()
                                .is_ok_and(|target| target == current)
                            {
                                return Err(UpdateError::Scope);
                            }
                        }
                        recover_pending(dir)?;
                    }
                    let candidate = match candidate {
                        Some(c) => c,
                        None => local_candidate(&bundle.ok_or(UpdateError::Scope)?, dir)?,
                    };
                    if !approved {
                        return Ok((candidate, None));
                    }
                    let intent = if candidate.product_line == PRODUCT_LINE {
                        InstallIntent::SameLine
                    } else {
                        InstallIntent::ToR2
                    };
                    let drafts = dir.join("drafts");
                    if !integrated && drafts.exists() {
                        let policy = if intent == InstallIntent::ToR2 {
                            securevault::local::installation::DraftPolicy::RequireEmpty
                        } else {
                            securevault::local::installation::DraftPolicy::Preserve
                        };
                        securevault::local::installation::replace_for_user(
                            &drafts,
                            policy,
                            || Ok(()),
                            || Ok(()),
                        )
                        .map_err(|e| match e.kind() {
                            std::io::ErrorKind::WouldBlock => UpdateError::Running,
                            std::io::ErrorKind::InvalidData => UpdateError::Drafts,
                            std::io::ErrorKind::Interrupted => UpdateError::Interrupted,
                            _ => UpdateError::Scope,
                        })?;
                    }
                    let request = prepare_install(dir, &candidate, intent, true)?;
                    Ok((candidate, Some(request)))
                })
                .await;
            let mut late = None;
            let drafts = if matches!(result, Err(UpdateError::Drafts)) {
                cx.background_executor()
                    .spawn(async move {
                        let dir = config_file()?.with_file_name("drafts");
                        let entries = std::fs::read_dir(dir)
                            .ok()?
                            .collect::<Result<Vec<_>, _>>()
                            .ok()?;
                        let count = entries
                            .iter()
                            .filter(|e| {
                                !matches!(
                                    e.file_name().to_str(),
                                    Some("startup.lock" | "active.lock")
                                )
                            })
                            .count();
                        (count > 0).then_some(count)
                    })
                    .await
            } else {
                None
            };
            let outcome = weak.update_in(cx, |s, w, cx| {
                s.busy = false;
                s.drafts = drafts;
                if s.cancelled {
                    if let Ok((_, Some(request))) = &result {
                        s.prepared = Some(request.clone());
                    }
                    s.cancel(w, cx);
                    return;
                }
                match &result {
                    Ok((candidate, request)) => {
                        s.candidate = Some(candidate.clone());
                        s.prepared = request.clone();
                        s.failure = None;
                    }
                    Err(e) => s.failure = Some(e.clone()),
                }
                s.dialog = AppDialog::open(if s.drafts.is_some() { 3 } else { 2 }, 0, w, cx);
                cx.notify();
            });
            if outcome.is_err() {
                if let Ok((_, Some(request))) = result {
                    late = Some(request);
                }
            }
            if let Some(request) = late {
                cx.background_executor()
                    .spawn(async move { cancel_prepared(&request) })
                    .await
                    .ok();
            }
        })
        .detach();
    }
}
impl Render for Installer {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let r2 = self
            .candidate
            .as_ref()
            .is_some_and(|c| c.product_line == ProductLine::R2);
        let recovery = self.bundle.is_none() && self.candidate.is_none();
        let (title, message) = match &self.failure {
            Some(UpdateError::RecoveryRequired) => ("up_title", "up_recovery"),
            Some(UpdateError::Running) => ("fl_r2_in_running_t", "fl_r2_in_running_d"),
            Some(UpdateError::Drafts) if self.drafts.is_some() => {
                ("fl_r2_in_drafts_t", "fl_r2_in_drafts_d")
            }
            Some(UpdateError::Drafts) => ("fl_r2_in_unread_t", "fl_r2_in_unread_d"),
            Some(UpdateError::Scope) => ("fl_r2_in_scope_t", "fl_r2_in_scope_d"),
            Some(UpdateError::Interrupted) => ("fl_r2_in_reopened_t", "fl_r2_in_reopened_d"),
            Some(_) => ("up_title", "up_verify_error"),
            None if self.busy => ("fl_r2_in_check_t", "fl_r2_in_check_d"),
            None if r2
                && self
                    .prepared
                    .as_ref()
                    .is_some_and(|r| r.identity.installed.is_none()) =>
            {
                ("fl_r2_in_fresh_t", "fl_r2_in_fresh_d")
            }
            None if r2 && self.prepared.is_some() => ("fl_r2_in_ready_t", "fl_r2_in_ready_d"),
            None if r2 => ("up_upgrade", "up_upgrade_m"),
            None if self.prepared.is_none() => ("up_title", "up_available"),
            _ => ("up_title", "up_ready"),
        };
        let version = self
            .candidate
            .as_ref()
            .map(|c| c.version.to_string())
            .unwrap_or_default();
        let weak = cx.weak_entity();
        let mut actions = vec![Action {
            label: tr(cx, "cancel").into(),
            destructive: false,
        }];
        let draft_actions =
            self.drafts.is_some() && matches!(self.failure, Some(UpdateError::Drafts));
        if draft_actions {
            actions.push(Action {
                label: tr(cx, "fl_r2_in_drafts_btn").into(),
                destructive: false,
            });
        }
        if self.bundle.is_some() || self.candidate.is_some() {
            actions.push(Action {
                label: tr(
                    cx,
                    if self.failure.is_some() {
                        "fl_r2_in_running_btn"
                    } else if r2 && self.prepared.is_some() {
                        "fl_r2_in_ready_btn"
                    } else if r2 {
                        "up_upgrade"
                    } else {
                        "up_restart"
                    },
                )
                .into(),
                destructive: false,
            });
        }
        if recovery {
            actions.push(Action {
                label: tr(cx, "up_retry").into(),
                destructive: false,
            });
        }
        self.dialog.render(
            Dialog {
                title: tr(cx, title)
                    .replace("{count}", &self.drafts.unwrap_or_default().to_string())
                    .into(),
                message: tr(cx, message).replace("{version}", &version).into(),
                tone: Tone::Warning,
                icon: icons::bytes("CircleAlert"),
                actions,
                default: 0,
                cancel: 0,
            },
            None,
            palette(cx),
            w,
            move |index, w, cx| {
                let _ = weak.update(cx, |s, wcx| {
                    if index == 0 {
                        s.cancel(w, wcx);
                    } else if index == 1 && draft_actions {
                        s.open_r1(w, wcx);
                    } else if !s.busy {
                        if recovery {
                            if let Some(config) =
                                config_file().and_then(|p| p.parent().map(PathBuf::from))
                            {
                                *EXIT.lock().unwrap() = Some(ExitIntent::Recover(config));
                                wcx.quit();
                            } else {
                                s.failure = Some(UpdateError::Scope);
                                wcx.notify();
                            }
                            return;
                        }
                        if let Some(request) = s.prepared.take() {
                            if s.integrated {
                                if Workspace::update_owners(wcx) != s.owners {
                                    s.prepared = Some(request);
                                    s.cancel(w, wcx);
                                    return;
                                }
                                wcx.global_mut::<Updates>().prepared = Some(request);
                                w.remove_window();
                                if !Workspace::begin_update(wcx) {
                                    cancelled(wcx);
                                }
                            } else {
                                *EXIT.lock().unwrap() = Some(ExitIntent::Install(request));
                                wcx.quit();
                            }
                        } else {
                            s.approved = s.candidate.is_some();
                            s.start(w, wcx);
                        }
                    }
                });
            },
        )
    }
}
fn local_candidate(
    bundle: &std::path::Path,
    config: &std::path::Path,
) -> Result<StoredCandidate, UpdateError> {
    use std::io::Read;
    let mut envelope = Vec::new();
    std::fs::File::open(bundle.join("feed.json"))
        .map_err(|_| UpdateError::Metadata)?
        .take(256 * 1024 + 1)
        .read_to_end(&mut envelope)
        .map_err(|_| UpdateError::Metadata)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| UpdateError::Expired)?
        .as_secs();
    let state = UpdateState::load(&config.join("update-state.json"))?;
    let feed = core::verify_feed(
        &envelope,
        include_bytes!("../../assets/updates/beta.pub"),
        now,
        state.accepted.as_ref(),
    )?;
    let identity = bootstrap_identity(config, &feed)?;
    let release = if let Some(installed) = identity.installed {
        let selection = core::select_release(&feed, &installed, TARGET)?;
        match selection.same_line {
            UpdateOffer::Installable(r) => r,
            _ => match selection.transition {
                Some(UpdateOffer::Installable(r)) => r,
                _ => return Err(UpdateError::Incompatible),
            },
        }
    } else {
        let release = feed
            .releases
            .iter()
            .find(|r| r.product_line == PRODUCT_LINE)
            .or_else(|| {
                feed.releases
                    .iter()
                    .find(|r| r.product_line == ProductLine::R2)
            })
            .ok_or(UpdateError::Incompatible)?
            .clone();
        let current = InstalledRelease::current();
        if release.updater_protocol > current.updater_protocol
            || (release.product_line == current.product_line
                && (release.settings_schema != current.settings_schema
                    || release.vault_format != current.vault_format))
        {
            return Err(UpdateError::Incompatible);
        }
        release
    };
    let artifact = release
        .targets
        .get(TARGET)
        .ok_or(UpdateError::Incompatible)?;
    let name = artifact
        .url
        .rsplit('/')
        .next()
        .filter(|s| {
            !s.is_empty() && !s.contains(['\\', ':', '%', '?', '#']) && *s != ".." && *s != "."
        })
        .ok_or(UpdateError::Metadata)?;
    let artifact_path = bundle
        .join(name)
        .canonicalize()
        .map_err(|_| UpdateError::Download)?;
    if artifact_path.parent()
        != Some(
            bundle
                .canonicalize()
                .map_err(|_| UpdateError::Scope)?
                .as_path(),
        )
    {
        return Err(UpdateError::Scope);
    }
    if core::hash_file(&artifact_path)? != (artifact.sha256, artifact.size) {
        return Err(UpdateError::Download);
    }
    Ok(StoredCandidate {
        envelope,
        artifact_path,
        product_line: release.product_line,
        version: release.version,
        automatic: false,
    })
}
pub(crate) fn standalone(bundle: Option<PathBuf>) {
    application().with_assets(assets::Assets).run(move |cx| {
        crate::register_handoff(None, cx);
        gpui_kit::init(cx);
        super::init_preferences_mode(cx, false);
        installer_window(bundle, false, None, cx);
    });
}
fn installer_window(
    bundle: Option<PathBuf>,
    integrated: bool,
    prepared: Option<InstallRequest>,
    cx: &mut App,
) {
    if integrated {
        cx.global_mut::<Updates>().installer_open = true;
        if prepared.is_none() {
            if let Ok(service) = &cx.global::<Updates>().service {
                service.suspend_installation();
            }
        }
    }
    let cleanup = prepared.clone();
    let pending = open_window(window_options(640., 360., cx), cx, move |w, cx| {
        cx.activate(true);
        w.activate_window();
        cx.new(|cx: &mut Context<Installer>| {
            let candidate = prepared.as_ref().map(|r| r.candidate.clone());
            let owners = if integrated {
                Workspace::update_owners(cx)
            } else {
                Vec::new()
            };
            let count = 2;
            let mut s = Installer {
                dialog: AppDialog::open(count, 0, w, cx),
                bundle,
                candidate,
                prepared,
                busy: false,
                failure: None,
                approved: false,
                cancelled: false,
                integrated,
                drafts: None,
                owners,
            };
            let weak = cx.weak_entity();
            w.on_window_should_close(cx, move |w, cx| {
                let _ = weak.update(cx, |s, cx| s.cancel(w, cx));
                false
            });
            if s.prepared.is_none() {
                if s.bundle.is_some() {
                    s.start(w, cx)
                } else {
                    s.failure = Some(UpdateError::RecoveryRequired)
                }
            }
            s
        })
    });
    cx.spawn(async move |cx| {
        if pending.await.is_err() {
            let result = cx
                .background_executor()
                .spawn(async move { cleanup.as_ref().map(cancel_prepared).transpose() })
                .await;
            if integrated {
                cx.update(|cx| {
                    cx.global_mut::<Updates>().installer_open = false;
                    if let Ok(s) = &cx.global::<Updates>().service {
                        s.installation_cancelled();
                    }
                    if let Err(e) = result {
                        error(e, cx);
                    }
                });
            }
        }
    })
    .detach();
}
