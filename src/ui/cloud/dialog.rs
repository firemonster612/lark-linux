//! The cloud accounts dialog: pick a provider, fill in its details, follow
//! rclone's sign-in and questions, and manage saved accounts.

mod accounts;

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, ClipboardItem, Context, Div, ElementId, FontWeight,
    KeyDownEvent, MouseButton, MouseDownEvent, SharedString, Stateful, Window,
};

use super::rclone::{self, Job, Provider, Question};
use crate::ui::browser::Browser;
use crate::ui::text_field::{FieldKey, TextField};
use crate::ui::theme::Theme;
use crate::ui::widgets::controls::{self as ui, STRONG};
use crate::ui::widgets::dialog::{self, Modal};
use crate::ui::widgets::{body_text, line_icon};

const SHEET_W: f32 = 500.;

pub(in crate::ui) struct Dialog {
    pub page: Page,
    pub modal: Modal,
}

pub(in crate::ui) enum Page {
    Accounts {
        /// The account whose Remove awaits confirmation.
        confirm: Option<String>,
        highlight: Option<String>,
    },
    Pick,
    Form(Form),
    /// rclone is running a setup step. `back` is the page to return to if
    /// the step fails.
    Working {
        name: String,
        provider: Provider,
        job: Arc<Job>,
        back: Box<Page>,
    },
    Ask(Ask),
}

impl Page {
    pub fn working(name: &str, provider: Provider, job: Arc<Job>, back: Page) -> Page {
        Page::Working {
            name: name.to_string(),
            provider,
            job,
            back: Box::new(back),
        }
    }

    /// The account a setup in progress is creating.
    pub fn setup_name(&self) -> Option<&str> {
        match self {
            Page::Working { name, .. } => Some(name),
            Page::Ask(ask) => Some(&ask.name),
            _ => None,
        }
    }

    /// Whether `job` is the step this page waits on.
    pub fn runs(&self, job: &Arc<Job>) -> bool {
        matches!(self, Page::Working { job: j, .. } if Arc::ptr_eq(j, job))
    }

    pub fn with_error(mut self, e: String) -> Page {
        match &mut self {
            Page::Form(form) => form.error = Some(e),
            Page::Ask(ask) => ask.error = Some(e),
            _ => {}
        }
        self
    }
}

const NAME: usize = 0;
const URL: usize = 1;
const USER: usize = 2;
const PASSWORD: usize = 3;
const LABELS: [&str; 4] = ["Name", "Server address", "User name", "Password"];
/// rclone's vendor value, its label and an example server address.
const VENDORS: [(&str, &str, &str); 5] = [
    (
        "nextcloud",
        "Nextcloud",
        "https://cloud.example.com/remote.php/dav/files/USER",
    ),
    (
        "owncloud",
        "ownCloud",
        "https://cloud.example.com/remote.php/webdav",
    ),
    ("fastmail", "Fastmail", "https://webdav.fastmail.com"),
    (
        "sharepoint",
        "SharePoint",
        "https://example.sharepoint.com/sites/Team/Documents",
    ),
    ("other", "Other", "https://dav.example.com"),
];

/// The details Lark asks for before handing over to rclone.
pub(in crate::ui) struct Form {
    pub provider: Provider,
    fields: Vec<TextField>,
    active: usize,
    vendor: usize,
    pub error: Option<String>,
}

impl Form {
    pub fn new(provider: Provider, taken: &[String]) -> Form {
        let name = rclone::free_name(provider.default_name(), taken);
        let len = name.len();
        let count = if provider == Provider::WebDav { 4 } else { 1 };
        let mut fields: Vec<TextField> = (0..count).map(|_| TextField::default()).collect();
        fields[NAME] = TextField::new(name, 0..len);
        Form {
            provider,
            fields,
            active: NAME,
            vendor: 0,
            error: None,
        }
    }

    fn text(&self, i: usize) -> &str {
        self.fields.get(i).map_or("", |f| f.text().trim())
    }

    pub fn problem(&self, taken: &[String]) -> Option<&'static str> {
        rclone::name_problem(self.text(NAME), taken).or_else(|| {
            let url = self.text(URL);
            (self.provider == Provider::WebDav
                && !(url.starts_with("https://") || url.starts_with("http://")))
            .then_some("Enter the server address, starting with https://")
        })
    }

    /// The account name, rclone parameters and password, which leaves the
    /// form here so only the rclone call holds it.
    pub fn take_request(&mut self) -> (String, Vec<(String, String)>, String) {
        let name = self.text(NAME).to_string();
        let mut params = Vec::new();
        if self.provider == Provider::WebDav {
            params.push(("url".into(), self.text(URL).to_string()));
            params.push(("vendor".into(), VENDORS[self.vendor].0.to_string()));
            if !self.text(USER).is_empty() {
                params.push(("user".into(), self.text(USER).to_string()));
            }
        }
        let secret = self
            .fields
            .get_mut(PASSWORD)
            .map(|f| std::mem::take(f).text().to_string())
            .unwrap_or_default();
        (name, params, secret)
    }
}

/// A question rclone asked during setup.
pub(in crate::ui) struct Ask {
    pub name: String,
    pub provider: Provider,
    pub question: Question,
    choice: usize,
    field: TextField,
    pub error: Option<String>,
}

impl Ask {
    pub fn new(name: String, provider: Provider, question: Question) -> Ask {
        let choice = question
            .choices
            .iter()
            .position(|(v, _)| *v == question.default)
            .unwrap_or(0);
        let field = if question.password {
            TextField::default()
        } else {
            TextField::at_end(question.default.clone())
        };
        let error = question.error.clone();
        Ask {
            name,
            provider,
            question,
            choice,
            field,
            error,
        }
    }

    /// A copy to come back to if the answer fails, without any password.
    pub fn retry(&self) -> Ask {
        let mut ask = Ask::new(self.name.clone(), self.provider, self.question.clone());
        ask.choice = self.choice;
        ask
    }

    pub fn take_value(&mut self) -> String {
        match self.question.choices.get(self.choice) {
            Some((value, _)) => value.clone(),
            None => std::mem::take(&mut self.field).text().to_string(),
        }
    }
}

impl Browser {
    pub(in crate::ui) fn render_cloud_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(p) = self.cloud.dialog.as_mut()?.modal.tick(window, cx) else {
            self.cloud.dialog = None;
            return None;
        };
        let dialog = self.cloud.dialog.as_ref()?;
        let t = &self.theme;
        let focused = dialog.modal.focus.is_focused(window);

        let (title, body, buttons) = match &dialog.page {
            Page::Accounts { confirm, highlight } => (
                "Cloud accounts".to_string(),
                self.accounts_body(confirm.as_deref(), highlight.as_deref(), cx),
                vec![
                    button("cloud-refresh", "Refresh", false, t)
                        .on_click(cx.listener(|this, _, _, cx| this.load_cloud(cx))),
                    button("cloud-to-add", "Add account", true, t).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.set_cloud_page(Page::Pick);
                            cx.notify();
                        },
                    )),
                ],
            ),
            Page::Pick => (
                "Add account".to_string(),
                self.pick_body(cx),
                vec![
                    button("cloud-manage", "Saved accounts", false, t).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.set_cloud_page(Page::Accounts {
                                confirm: None,
                                highlight: None,
                            });
                            cx.notify();
                        },
                    )),
                ],
            ),
            Page::Form(form) => (
                format!("Add {}", form.provider.label()),
                self.form_body(form, focused, cx),
                vec![
                    button("cloud-back", "Back", false, t).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.set_cloud_page(Page::Pick);
                            cx.notify();
                        },
                    )),
                    button(
                        "cloud-submit",
                        if form.provider.oauth() {
                            "Sign in with browser"
                        } else {
                            "Add account"
                        },
                        true,
                        t,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.cloud_submit(cx))),
                ],
            ),
            Page::Working {
                provider,
                job,
                back,
                ..
            } => (
                provider.label().to_string(),
                self.working_body(*provider, job, matches!(**back, Page::Form(_))),
                vec![button("cloud-cancel", "Cancel", false, t).on_click({
                    let job = job.clone();
                    move |_, _, _| job.cancel()
                })],
            ),
            Page::Ask(ask) => (
                format!("Set up {}", ask.provider.label()),
                self.ask_body(ask, focused, cx),
                vec![
                    button("cloud-abandon", "Stop setup", false, t)
                        .on_click(cx.listener(|this, _, _, cx| this.cloud_stop_setup(cx))),
                    button("cloud-continue", "Continue", true, t)
                        .on_click(cx.listener(|this, _, _, cx| this.cloud_answer(cx))),
                ],
            ),
        };

        let sheet = div()
            .id("cloud-dialog")
            .key_context("CloudDialog")
            .track_focus(&dialog.modal.focus)
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::cloud_key))
            .child(dialog::title(title, t))
            .child(dialog::body(div().id("cloud-body").child(body), None, t))
            .child(dialog::actions(None, buttons));

        Some(dialog::frame(
            &dialog.modal,
            p,
            SHEET_W,
            sheet,
            cx.listener(|this, _, _, cx| {
                // A click outside never drops a setup halfway.
                let busy = this
                    .cloud
                    .dialog
                    .as_ref()
                    .is_some_and(|d| d.page.setup_name().is_some());
                if !busy {
                    this.close_cloud_dialog(cx);
                }
            }),
            window,
            t,
        ))
    }

    fn missing_rclone(&self) -> Option<AnyElement> {
        let missing = matches!(self.cloud.rclone, Some(None));
        missing.then(|| {
            ui::note(rclone::NOT_INSTALLED, &self.theme)
                .text_color(self.theme.error)
                .pb(px(8.))
                .into_any_element()
        })
    }

    fn pick_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let ready = matches!(self.cloud.rclone, Some(Some(_)));
        let hover = t.hover;
        let rows = Provider::ALL.into_iter().map(|p| {
            let detail = match p {
                Provider::Drive => "Sign in with your Google account",
                Provider::OneDrive => "Personal, Business or SharePoint",
                Provider::Dropbox => "Sign in with your Dropbox account",
                Provider::WebDav => "Nextcloud, ownCloud and other servers",
            };
            div()
                .id(p.kind())
                .flex()
                .items_center()
                .gap(px(11.))
                .h(px(48.))
                .mx(px(-8.))
                .px(px(8.))
                .rounded(px(6.))
                .when(ready, |d| d.hover(move |d| d.bg(hover)))
                .when(!ready, |d| d.opacity(0.38))
                .child(line_icon("cloud", 20., t.fg.opacity(0.78)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(p.label())
                        .child(div().text_size(px(12.)).text_color(t.fg2).child(detail)),
                )
                .when(ready, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        let form = Form::new(p, &this.cloud.names());
                        this.set_cloud_page(Page::Form(form));
                        cx.notify();
                    }))
                })
        });
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(self.missing_rclone())
            .child(ui::note(
                "rclone signs in and keeps your tokens and passwords. Connected accounts appear in places.",
                t,
            ).pb(px(10.)))
            .children(rows)
            .when(!ready, |d| {
                d.child(
                    div().flex().pt(px(10.)).child(
                        button("cloud-recheck", "Check again", false, t)
                            .on_click(cx.listener(|this, _, _, cx| this.load_cloud(cx))),
                    ),
                )
            })
            .into_any_element()
    }

    fn form_body(&self, form: &Form, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let mut body = div().flex().flex_col().gap(px(14.));
        if form.provider.oauth() {
            body = body.child(ui::note(
                format!(
                    "rclone opens {} in your browser. Sign in there and allow access. Lark never sees your password or token.",
                    form.provider.label()
                ),
                t,
            ));
        }
        for (i, field) in form.fields.iter().enumerate() {
            // The type comes first because it sets the address example.
            if i == URL {
                body = body.child(self.vendor_choice(form.vendor, cx));
            }
            let hint = if i == URL { VENDORS[form.vendor].2 } else { "" };
            let active = focused && form.active == i;
            body = body.child(labeled(
                LABELS[i],
                self.field_box(i, field, active, i == PASSWORD, hint, cx),
                t,
            ));
        }
        if form.provider == Provider::WebDav {
            body = body.child(ui::note(
                "rclone stores the password in its own settings, obscured.",
                t,
            ));
        }
        body.children(
            form.error
                .as_ref()
                .map(|e| ui::note(e.clone(), t).text_color(t.error)),
        )
        .into_any_element()
    }

    fn vendor_choice(&self, selected: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let options = VENDORS.iter().enumerate().map(|(i, (_, label, _))| {
            ui::segment(("cloud-vendor", i), *label, i == selected, t).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(Dialog {
                        page: Page::Form(form),
                        ..
                    }) = &mut this.cloud.dialog
                    {
                        form.vendor = i;
                        cx.notify();
                    }
                },
            ))
        });
        labeled(
            "Server type",
            div()
                .flex()
                .child(ui::segments(t).flex_wrap().children(options)),
            t,
        )
    }

    /// An input box for field `i` of the form or, with `i` of `usize::MAX`,
    /// the answer to a question. A password shows dots; an empty field shows
    /// `hint`.
    fn field_box(
        &self,
        i: usize,
        field: &TextField,
        focused: bool,
        masked: bool,
        hint: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let shown = if masked {
            let dots = "•".repeat(field.text().chars().count());
            TextField::at_end(dots).render(t, focused, "", cx, |_: &mut Self| None)
        } else {
            field.render(t, focused, hint, cx, |this: &mut Self| this.cloud_field())
        };
        ui::input(("cloud-field", i), focused, false, t)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    if let Some(dialog) = &mut this.cloud.dialog {
                        window.focus(&dialog.modal.focus);
                        if let Page::Form(form) = &mut dialog.page {
                            form.active = i;
                        }
                    }
                    if !masked {
                        if let Some(f) = this.cloud_field() {
                            f.mouse_down(e.position.x, e.click_count, e.modifiers.shift);
                        }
                    }
                    cx.notify();
                }),
            )
            .child(shown)
    }

    fn working_body(&self, provider: Provider, job: &Arc<Job>, first: bool) -> AnyElement {
        let t = &self.theme;
        let (headline, text) = if provider.oauth() && first {
            (
                "Waiting for you to sign in…",
                format!(
                    "Your browser should show the {} sign-in page. Sign in and allow access, then come back here.",
                    provider.label()
                ),
            )
        } else {
            ("Talking to rclone…", "This can take a moment.".to_string())
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.))
            .py(px(24.))
            .child(line_icon("cloud", 40., t.fg2))
            .child(
                div()
                    .pt(px(4.))
                    .text_size(px(15.))
                    .font_weight(STRONG)
                    .child(body_text("working-title", headline, t)),
            )
            .child(div().text_color(t.fg2).text_center().child(body_text(
                "working-message",
                text,
                t,
            )))
            .children(job.link().map(|link| {
                div()
                    .pt(px(8.))
                    .child(button("cloud-link", "Open sign-in page", true, t).on_click(
                        move |_, _, cx| {
                            cx.open_url(&link);
                        },
                    ))
            }))
            .into_any_element()
    }

    fn ask_body(&self, ask: &Ask, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let q = &ask.question;
        let hover = t.hover;
        let mut body = div().flex().flex_col().gap(px(2.)).child(
            div().pb(px(10.)).whitespace_normal().child(body_text(
                "rclone-help",
                q.help.clone(),
                t,
            )),
        );
        if q.choices.is_empty() {
            body = body.child(self.field_box(usize::MAX, &ask.field, focused, q.password, "", cx));
        } else {
            body = body.children(q.choices.iter().enumerate().map(|(i, (value, help))| {
                let on = i == ask.choice;
                let label: SharedString = if help.is_empty() {
                    value.clone().into()
                } else {
                    help.clone().into()
                };
                div()
                    .id(("cloud-choice", i))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .min_h(px(32.))
                    .mx(px(-8.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .when(on, |d| d.bg(hover).font_weight(STRONG))
                    .when(!on, |d| d.hover(move |d| d.bg(hover)))
                    .child(ui::radio(on, t))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(body_text("choice-label", label, t)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(Dialog {
                            page: Page::Ask(ask),
                            ..
                        }) = &mut this.cloud.dialog
                        {
                            ask.choice = i;
                            cx.notify();
                        }
                    }))
            }));
        }
        body.children(
            ask.error
                .as_ref()
                .map(|e| ui::note(e.clone(), t).text_color(t.error).pt(px(8.))),
        )
        .into_any_element()
    }

    /// The text field keys go to, if the page has one.
    fn cloud_field(&mut self) -> Option<&mut TextField> {
        match &mut self.cloud.dialog.as_mut()?.page {
            Page::Form(form) => form.fields.get_mut(form.active),
            Page::Ask(ask) if ask.question.choices.is_empty() => Some(&mut ask.field),
            _ => None,
        }
    }

    /// Escape closes; Tab moves between fields; Up and Down pick a choice;
    /// Enter submits; anything else goes to the focused field.
    fn cloud_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let key = &e.keystroke;
        let Some(dialog) = &mut self.cloud.dialog else {
            return;
        };
        match (&mut dialog.page, key.key.as_str()) {
            (Page::Working { job, .. }, "escape") => return job.cancel(),
            (_, "escape") => return self.close_cloud_dialog(cx),
            (Page::Form(form), "tab") => {
                let n = form.fields.len();
                form.active = if key.modifiers.shift {
                    (form.active + n - 1) % n
                } else {
                    (form.active + 1) % n
                };
                return cx.notify();
            }
            (Page::Form(_), "enter") => return self.cloud_submit(cx),
            (Page::Ask(_), "enter") => return self.cloud_answer(cx),
            (Page::Ask(ask), "up" | "down") if !ask.question.choices.is_empty() => {
                let last = ask.question.choices.len() - 1;
                ask.choice = if key.key == "up" {
                    ask.choice.saturating_sub(1)
                } else {
                    (ask.choice + 1).min(last)
                };
                return cx.notify();
            }
            _ => {}
        }
        let paste = || cx.read_from_clipboard().and_then(|c| c.text());
        let masked = matches!(&dialog.page, Page::Form(f) if f.active == PASSWORD)
            || matches!(&dialog.page, Page::Ask(a) if a.question.password);
        let Some(field) = self.cloud_field() else {
            return;
        };
        match field.key(key, paste) {
            // A password is never copied out.
            FieldKey::Copied(text) if !masked => {
                cx.write_to_clipboard(ClipboardItem::new_string(text))
            }
            _ => {}
        }
        cx.notify();
    }
}

fn labeled(label: &'static str, control: impl IntoElement, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .child(ui::field_label(label, t))
        .child(control)
}

fn button(
    id: impl Into<ElementId>,
    label: &'static str,
    primary: bool,
    t: &Theme,
) -> Stateful<Div> {
    ui::button(id, label, primary, true, t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_checks_and_hands_over_the_password_once() {
        let mut form = Form::new(Provider::WebDav, &["webdav".to_string()]);
        assert_eq!(form.text(NAME), "webdav2");
        assert!(form.problem(&[]).unwrap().contains("https://"));
        form.fields[URL] = TextField::at_end("https://dav.example.test/remote.php/dav".into());
        form.fields[USER] = TextField::at_end("ada".into());
        form.fields[PASSWORD] = TextField::at_end("hunter2".into());
        assert_eq!(form.problem(&[]), None);
        let (name, params, secret) = form.take_request();
        assert_eq!(name, "webdav2");
        assert_eq!(secret, "hunter2");
        assert!(params.contains(&("vendor".into(), "nextcloud".into())));
        assert_eq!(form.text(PASSWORD), "");
    }

    #[test]
    fn ask_starts_on_the_default_choice() {
        let q = Question {
            state: "s".into(),
            help: "Pick".into(),
            default: "b".into(),
            choices: vec![("a".into(), "A".into()), ("b".into(), "B".into())],
            exclusive: true,
            password: false,
            error: None,
        };
        let mut ask = Ask::new("x".into(), Provider::OneDrive, q);
        assert_eq!(ask.take_value(), "b");
    }
}
