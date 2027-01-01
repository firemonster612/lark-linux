//! The cloud accounts dialog: pick a provider, fill in its details, follow
//! rclone's sign-in and questions, and manage saved accounts.

mod accounts;

use std::sync::Arc;

use gpui::{div, prelude::*, px, AnyElement, Context, KeyDownEvent, SharedString, Window};

use super::rclone::{self, Job, Provider, Question};
use crate::ui::browser::Browser;
use crate::ui::text_field::TextField;
use crate::ui::widgets::controls::{self as ui, Control};
use crate::ui::widgets::dialog::{self, text_box, Modal, Sheet, TextBox};
use crate::ui::widgets::{body_text, line_icon};

pub(in crate::ui) struct Dialog {
    pub page: Page,
    pub modal: Modal,
}

impl Dialog {
    /// Shows `page` and puts the keyboard where it starts.
    pub fn turn_to(&mut self, page: Page) {
        if page.starts_typing() {
            self.modal.focus_first();
        } else {
            self.modal.focus_sheet();
        }
        self.page = page;
    }
}

impl dialog::Dialog for Dialog {
    const NAME: &'static str = "CloudDialog";
    const WIDTH: f32 = dialog::FORM;

    fn modal(b: &mut Browser) -> Option<&mut Modal> {
        b.cloud.dialog.as_mut().map(|d| &mut d.modal)
    }

    fn text(b: &mut Browser, ix: usize) -> Option<&mut TextField> {
        match &mut b.cloud.dialog.as_mut()?.page {
            Page::Form(form) => form.fields.get_mut(ix),
            Page::Ask(ask) if ask.question.choices.is_empty() => Some(&mut ask.field),
            _ => None,
        }
    }

    fn edited(b: &mut Browser, _: usize, _: &mut Context<Browser>) {
        match b.cloud.dialog.as_mut().map(|d| &mut d.page) {
            Some(Page::Form(form)) => form.error = None,
            Some(Page::Ask(ask)) => ask.error = None,
            _ => {}
        }
    }

    fn submit(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        match b.cloud.dialog.as_ref().map(|d| &d.page) {
            Some(Page::Form(_)) => b.cloud_submit(cx),
            Some(Page::Ask(_)) => b.cloud_answer(cx),
            _ => {}
        }
    }

    fn close(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        match b.cloud.dialog.as_ref().map(|d| &d.page) {
            Some(Page::Working { job, .. }) => job.cancel(),
            _ => b.close_cloud_dialog(cx),
        }
    }

    /// A click outside never drops a setup halfway.
    fn dismiss(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        let dialog = b.cloud.dialog.as_ref();
        if dialog.is_some_and(|d| d.page.setup_name().is_none()) {
            b.close_cloud_dialog(cx);
        }
    }

    /// Up and Down pick an answer.
    fn key(b: &mut Browser, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Browser>) -> bool {
        let Some(Page::Ask(ask)) = b.cloud.dialog.as_mut().map(|d| &mut d.page) else {
            return false;
        };
        let last = ask.question.choices.len().saturating_sub(1);
        ask.choice = match e.keystroke.key.as_str() {
            "up" => ask.choice.saturating_sub(1),
            "down" => (ask.choice + 1).min(last),
            _ => return false,
        };
        cx.notify();
        true
    }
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

    /// Whether the page starts on a text box.
    pub fn starts_typing(&self) -> bool {
        match self {
            Page::Form(_) => true,
            Page::Ask(ask) => ask.question.choices.is_empty(),
            _ => false,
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
const LABELS: [&str; 4] = ["Name", "Address", "User name", "Password"];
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
        let sheet = match &dialog.page {
            Page::Accounts { confirm, highlight } => Sheet::new(dialog::title("Cloud accounts", t))
                .rows(self.missing_rclone(cx))
                .row(self.accounts_body(confirm.as_deref(), highlight.as_deref(), cx))
                .buttons([
                    ui::button("cloud-refresh", "Refresh", false, true, t)
                        .on_click(cx.listener(|this, _, _, cx| this.load_cloud(cx))),
                    self.cloud_close("Close", cx),
                    self.cloud_go("cloud-to-add", "Add account", true, || Page::Pick, cx),
                ]),
            Page::Pick => Sheet::new(dialog::title("Add account", t))
                .rows(self.missing_rclone(cx))
                .row(self.pick_body(cx))
                .status("rclone keeps your tokens and passwords.", false, t)
                .buttons([
                    self.cloud_go(
                        "cloud-manage",
                        "Saved accounts",
                        false,
                        accounts::listing,
                        cx,
                    ),
                    self.cloud_close("Cancel", cx),
                ]),
            Page::Form(form) => {
                let label = if form.provider.oauth() {
                    "Sign in with browser"
                } else {
                    "Add account"
                };
                Sheet::new(dialog::title(format!("Add {}", form.provider.label()), t))
                    .rows(self.form_rows(form, &dialog.modal, window, cx))
                    .buttons([
                        self.cloud_go("cloud-back", "Back", false, || Page::Pick, cx),
                        ui::button("cloud-submit", label, true, true, t)
                            .on_click(cx.listener(|this, _, _, cx| this.cloud_submit(cx))),
                    ])
            }
            Page::Working {
                provider,
                job,
                back,
                ..
            } => {
                let first = matches!(**back, Page::Form(_));
                let cancel = job.clone();
                let link = job.link().map(|link| {
                    ui::button("cloud-link", "Open sign-in page", true, true, t)
                        .on_click(move |_, _, cx| cx.open_url(&link))
                });
                Sheet::new(dialog::title(format!("Add {}", provider.label()), t))
                    .row(self.working_body(*provider, first))
                    .buttons([ui::button("cloud-cancel", "Cancel", false, true, t)
                        .on_click(move |_, _, _| cancel.cancel())])
                    .buttons(link)
            }
            Page::Ask(ask) => {
                Sheet::new(dialog::title(format!("Set up {}", ask.provider.label()), t))
                    .rows(self.ask_rows(ask, &dialog.modal, window, cx))
                    .buttons([
                        ui::button("cloud-abandon", "Stop setup", false, true, t)
                            .on_click(cx.listener(|this, _, _, cx| this.cloud_stop_setup(cx))),
                        ui::button("cloud-continue", "Continue", true, true, t)
                            .on_click(cx.listener(|this, _, _, cx| this.cloud_answer(cx))),
                    ])
            }
        };
        Some(sheet.show::<Dialog>(&dialog.modal, p, window, cx, t))
    }

    /// A button that turns to another page.
    fn cloud_go(
        &self,
        id: &'static str,
        label: &'static str,
        primary: bool,
        page: fn() -> Page,
        cx: &mut Context<Self>,
    ) -> Control {
        ui::button(id, label, primary, true, &self.theme).on_click(cx.listener(
            move |this, _, _, cx| {
                this.set_cloud_page(page());
                cx.notify();
            },
        ))
    }

    fn cloud_close(&self, label: &'static str, cx: &mut Context<Self>) -> Control {
        ui::button("cloud-close", label, false, true, &self.theme)
            .on_click(cx.listener(|this, _, _, cx| this.close_cloud_dialog(cx)))
    }

    /// What to do when rclone isn't installed, with a button to look again.
    fn missing_rclone(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = &self.theme;
        matches!(self.cloud.rclone, Some(None)).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(12.))
                .child(ui::failure(rclone::NOT_INSTALLED, t).flex_1())
                .child(
                    ui::button("cloud-recheck", "Check again", false, true, t)
                        .on_click(cx.listener(|this, _, _, cx| this.load_cloud(cx))),
                )
                .into_any_element()
        })
    }

    fn pick_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let ready = matches!(self.cloud.rclone, Some(Some(_)));
        let shown = if ready { 1. } else { ui::DIMMED };
        let rows = Provider::ALL.into_iter().map(|p| {
            let (icon, detail) = match p {
                Provider::Drive => ("google-drive", "Sign in with your Google account"),
                Provider::OneDrive => ("onedrive", "Personal, Business or SharePoint"),
                Provider::Dropbox => ("dropbox", "Sign in with your Dropbox account"),
                Provider::WebDav => ("server", "Nextcloud, ownCloud and other servers"),
            };
            ui::list_row(p.kind(), ready, t)
                .why("Needs rclone", t)
                .text_color(t.fg.opacity(shown))
                .child(line_icon(icon, 20., t.fg.opacity(0.78 * shown)))
                .child(ui::two_lines(p.label(), detail, t))
                .when(ready, |d| {
                    d.child(line_icon("chevron", 16., t.fg2))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let form = Form::new(p, &this.cloud.names());
                            this.set_cloud_page(Page::Form(form));
                            cx.notify();
                        }))
                })
        });
        div().flex().flex_col().children(rows).into_any_element()
    }

    fn form_rows(
        &self,
        form: &Form,
        modal: &Modal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = &self.theme;
        let mut rows = Vec::new();
        for (i, field) in form.fields.iter().enumerate() {
            // The type comes first because it sets the address example.
            if i == URL {
                let vendors = ui::segments(
                    "cloud-vendor",
                    VENDORS.iter().enumerate().map(|(i, v)| (i, v.1)),
                    form.vendor,
                    cx.listener(|this, vendor: &usize, _, cx| {
                        if let Some(Dialog {
                            page: Page::Form(form),
                            ..
                        }) = &mut this.cloud.dialog
                        {
                            form.vendor = *vendor;
                            cx.notify();
                        }
                    }),
                    t,
                );
                rows.push(ui::row("Server type", div().flex().child(vendors), t));
            }
            let look = TextBox {
                placeholder: if i == URL { VENDORS[form.vendor].2 } else { "" },
                secret: i == PASSWORD,
                ..TextBox::default()
            };
            let input = text_box::<Dialog>(i, field, look, modal, window, cx, t);
            rows.push(ui::row(LABELS[i], input, t));
        }
        let note = if form.provider.oauth() {
            format!(
                "rclone opens {} in your browser. Sign in there and allow access. Lark never sees your password or token.",
                form.provider.label()
            )
        } else {
            "rclone stores the password in its own settings, obscured.".into()
        };
        rows.push(ui::under(ui::note(note, t)));
        rows.extend(form.error.clone().map(|e| ui::under(ui::failure(e, t))));
        rows.into_iter()
            .map(IntoElement::into_any_element)
            .collect()
    }

    fn working_body(&self, provider: Provider, first: bool) -> impl IntoElement {
        let (title, detail) = if provider.oauth() && first {
            (
                "Waiting for you to sign in…",
                format!(
                    "Sign in to {} in your browser and allow access, then come back here.",
                    provider.label()
                ),
            )
        } else {
            ("Talking to rclone…", "This can take a moment.".to_string())
        };
        ui::empty("cloud", title, detail, &self.theme)
    }

    fn ask_rows(
        &self,
        ask: &Ask,
        modal: &Modal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = &self.theme;
        let q = &ask.question;
        let help = div()
            .whitespace_normal()
            .child(body_text("rclone-help", q.help.clone(), t));
        let answer = if q.choices.is_empty() {
            let look = TextBox {
                secret: q.password,
                invalid: ask.error.is_some(),
                ..TextBox::default()
            };
            text_box::<Dialog>(0, &ask.field, look, modal, window, cx, t).into_any_element()
        } else {
            let choices = q.choices.iter().enumerate().map(|(i, (value, help))| {
                let on = i == ask.choice;
                let label: SharedString = if help.is_empty() { value } else { help }.clone().into();
                ui::list_row(("cloud-choice", i), true, t)
                    .min_h(px(36.))
                    .child(ui::radio(on, t))
                    .child(div().flex_1().min_w_0().py(px(4.)).child(label))
                    .when(on, |d| d.font_weight(ui::STRONG))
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
            });
            div().flex().flex_col().children(choices).into_any_element()
        };
        let mut rows = vec![help.into_any_element(), answer];
        rows.extend(
            ask.error
                .clone()
                .map(|e| ui::failure(e, t).into_any_element()),
        );
        rows
    }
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
            password: false,
            error: None,
        };
        let mut ask = Ask::new("x".into(), Provider::OneDrive, q);
        assert_eq!(ask.take_value(), "b");
    }
}
