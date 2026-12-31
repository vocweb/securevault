use super::*;
use securevault::appearance::app_dialog::{
    Action, AppDialog, Dialog, DocumentRow, Tone, documents, path_block,
};

pub(in crate::ui::workspace) enum Pending {
    Open(open::OpenIssue),
    Save(Box<Question>),
}

pub(in crate::ui::workspace) enum Body {
    None,
    Choices(&'static [&'static str], usize, &'static str),
    Path(&'static str, PathBuf),
    Documents(Vec<DocumentRow>),
}

pub(in crate::ui::workspace) enum Kind {
    Warning,
    Error,
    Unverified,
    Picker,
    Info,
    Recreate,
    Trash,
    Delete,
}

pub(in crate::ui::workspace) struct Question {
    prompt: Prompt,
    default: usize,
    respond: Box<dyn FnOnce((usize, Option<usize>))>,
}

pub(in crate::ui::workspace) struct Notice {
    dialog: AppDialog,
    question: Question,
}

impl Notice {
    pub(in crate::ui::workspace) fn open(question: Question, w: &mut Window, cx: &mut App) -> Self {
        let prompt = &question.prompt;
        let mut dialog = AppDialog::open(prompt.buttons.len(), prompt.first, w, cx);
        if let Body::Choices(labels, current, _) = prompt.body {
            dialog = dialog.with_choices(labels, current, w, cx);
        }
        Self { dialog, question }
    }

    pub(in crate::ui::workspace) fn render(&self, w: &Window, cx: &Context<Workspace>) -> Div {
        let workspace = cx.weak_entity();
        let q = &self.question.prompt;
        let p = palette(cx);
        let (tone, icon) = match q.kind {
            Kind::Warning => (Tone::Warning, "TriangleAlert"),
            Kind::Error => (Tone::Danger, "CircleAlert"),
            Kind::Unverified => (Tone::Danger, "CircleHelp"),
            Kind::Picker => (Tone::Info, "FileCode"),
            Kind::Info => (Tone::Info, "Info"),
            Kind::Recreate => (Tone::Info, "FilePlus"),
            Kind::Trash => (Tone::Warning, "Delete"),
            Kind::Delete => (Tone::Danger, "Delete"),
        };
        let body = match &q.body {
            Body::None => None,
            Body::Choices(_, _, hint) => {
                self.dialog
                    .choice_body(tr(cx, "ad_enc_current").into(), tr(cx, hint).into(), p)
            }
            Body::Path(label, path) => {
                let path = path.to_string_lossy();
                let (dir, name) = open::location_parts(&path);
                Some(
                    path_block(
                        tr(cx, label).into(),
                        dir.to_owned().into(),
                        name.to_owned().into(),
                        p,
                        cx,
                    )
                    .into_any_element(),
                )
            }
            Body::Documents(rows) => {
                Some(documents(rows.iter().cloned(), p, cx).into_any_element())
            }
        };
        let spec = Dialog {
            title: q.title.clone().into(),
            message: q.message.clone().into(),
            tone,
            icon: icons::bytes(icon),
            actions: q
                .buttons
                .iter()
                .map(|&key| Action {
                    label: tr(cx, key).into(),
                    destructive: matches!(
                        key,
                        "p04_btn_discard"
                            | "p04_btn_discard_all"
                            | "p04_overwrite"
                            | "p04_reload"
                            | "p05_btn_delete"
                            | "p05_btn_replace"
                    ),
                })
                .collect(),
            default: self.question.default,
            cancel: q
                .buttons
                .iter()
                .position(|key| *key == "cancel")
                .unwrap_or(0),
        };
        let identity = self.dialog.identity();
        self.dialog.render(spec, body, p, w, move |choice, w, cx| {
            let _ = workspace.update(cx, |s, cx| {
                if !s
                    .save_notice
                    .as_ref()
                    .is_some_and(|n| n.dialog.identity() == identity)
                {
                    return;
                }
                if let Some(mut notice) = s.save_notice.take()
                    && notice.dialog.answer(w, cx)
                {
                    (notice.question.respond)((choice, notice.dialog.selected_index()));
                    s.show_next_notice(w, cx);
                    cx.notify();
                }
            });
        })
    }
}

pub(in crate::ui::workspace) struct Prompt {
    pub title: String,
    pub message: String,
    pub kind: Kind,
    pub body: Body,
    pub buttons: &'static [&'static str],
    pub first: usize,
}

impl Prompt {
    pub fn ok(title: String, message: String, kind: Kind) -> Self {
        Self {
            title,
            message,
            kind,
            body: Body::None,
            buttons: &["p04_btn_ok"],
            first: 0,
        }
    }

    pub async fn ask(
        self,
        weak: &WeakEntity<Workspace>,
        cx: &mut AsyncWindowContext,
    ) -> Option<(usize, Option<usize>)> {
        let default = self.buttons.len() - 1;
        self.ask_with_default(default, weak, cx).await
    }

    pub async fn ask_with_default(
        self,
        default: usize,
        weak: &WeakEntity<Workspace>,
        cx: &mut AsyncWindowContext,
    ) -> Option<(usize, Option<usize>)> {
        let (respond, answer) = completion();
        let question = Question {
            prompt: self,
            default,
            respond: Box::new(respond),
        };
        weak.update_in(cx, |s, w, cx| {
            s.pending_notices
                .push_back(Pending::Save(Box::new(question)));
            s.show_next_notice(w, cx);
        })
        .ok()?;
        Some(answer.await)
    }
}
