//! Adding an account: the dialog's pages, rclone's questions and the
//! sign-in it waits for.

use std::sync::Arc;

use gpui::{Context, Window};

use crate::ui::browser::Browser;
use crate::ui::widgets::dialog::Modal;

use super::dialog::{Dialog, Page};
use super::rclone::{Job, Rclone, Step};
use super::{dialog, rclone};

impl Browser {
    /// The one field's Add cloud account command.
    pub(in crate::ui) fn add_cloud_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_cloud_dialog(Page::Pick, window, cx);
    }

    pub(super) fn open_cloud_dialog(
        &mut self,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fallback = self.files_focus.clone();
        let previous = self.cloud.dialog.as_mut().map(|d| &mut d.modal);
        let modal = Modal::open(previous, &fallback, window, cx);
        self.cloud.dialog = Some(Dialog { page, modal });
        self.load_cloud(cx);
        cx.notify();
    }

    /// Closes the dialog and stops a sign-in in progress. Nothing is deleted:
    /// an account left half set up shows in the list with Remove.
    pub(super) fn close_cloud_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.cloud.dialog else {
            return;
        };
        if let Page::Working { job, .. } = &dialog.page {
            job.cancel();
        }
        dialog.modal.close();
        if dialog.page.setup_name().is_some() {
            self.load_cloud(cx);
        }
        cx.notify();
    }

    /// Stops the setup at an rclone question. The account rclone has saved
    /// so far stays, marked in the list so it can be removed.
    pub(super) fn cloud_stop_setup(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.cloud.dialog.as_ref().and_then(|d| d.page.setup_name()) else {
            return;
        };
        let note = format!("Stopped setting up {name}. Remove it here if you don't need it.");
        let page = Page::Accounts {
            confirm: None,
            highlight: Some(name.to_string()),
        };
        self.set_cloud_page(page);
        self.show_notice(note, false, cx);
        self.load_cloud(cx);
        cx.notify();
    }

    /// Starts rclone's setup from the filled-in form.
    pub(super) fn cloud_submit(&mut self, cx: &mut Context<Self>) {
        let names = self.cloud.names();
        let Some(rclone) = self.cloud.rclone() else {
            return;
        };
        let Some(Dialog {
            page: Page::Form(form),
            ..
        }) = &mut self.cloud.dialog
        else {
            return;
        };
        if let Some(problem) = form.problem(&names) {
            form.error = Some(problem.into());
            return cx.notify();
        }
        form.error = None;
        let provider = form.provider;
        let (name, params, secret) = form.take_request();
        let job = Arc::new(Job::default());
        let back = std::mem::replace(&mut self.cloud.dialog.as_mut().unwrap().page, Page::Pick);
        self.set_cloud_page(Page::working(&name, provider, job.clone(), back));
        self.run_setup(name.clone(), job.clone(), cx, move || {
            start_setup(&rclone, &name, provider, &params, &secret, &job)
        });
    }

    /// Sends the answer to rclone's current question.
    pub(super) fn cloud_answer(&mut self, cx: &mut Context<Self>) {
        let Some(rclone) = self.cloud.rclone() else {
            return;
        };
        let Some(Dialog {
            page: Page::Ask(ask),
            ..
        }) = &mut self.cloud.dialog
        else {
            return;
        };
        let back = Page::Ask(ask.retry());
        let value = ask.take_value();
        let (name, provider, state) = (ask.name.clone(), ask.provider, ask.question.state.clone());
        let password = ask.question.password;
        let job = Arc::new(Job::default());
        self.set_cloud_page(Page::working(&name, provider, job.clone(), back));
        self.run_setup(name.clone(), job.clone(), cx, move || {
            rclone.answer(&name, &state, &value, password, &job)
        });
    }

    pub(super) fn set_cloud_page(&mut self, page: Page) {
        if let Some(dialog) = &mut self.cloud.dialog {
            dialog.turn_to(page);
        }
    }

    /// Runs one setup step in the background and shows what comes next.
    fn run_setup(
        &mut self,
        name: String,
        job: Arc<Job>,
        cx: &mut Context<Self>,
        step: impl FnOnce() -> Result<Step, String> + Send + 'static,
    ) {
        cx.notify();
        // Redraw while rclone waits, to show its sign-in link once printed.
        let ticking = job.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(400))
                .await;
            let current = this.update(cx, |this, cx| {
                cx.notify();
                this.cloud
                    .dialog
                    .as_ref()
                    .is_some_and(|d| d.page.runs(&ticking))
            });
            if !matches!(current, Ok(true)) {
                break;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { step() }).await;
            this.update(cx, |this, cx| {
                let Some(dialog) = &mut this.cloud.dialog else {
                    return;
                };
                if !dialog.page.runs(&job) {
                    return;
                }
                let Page::Working { provider, back, .. } =
                    std::mem::replace(&mut dialog.page, Page::Pick)
                else {
                    unreachable!("runs() checked the page")
                };
                match result {
                    Ok(Step::Done) => {
                        dialog.modal.close();
                        this.show_notice(format!("Added {name}"), false, cx);
                        this.load_cloud_then_open(name, cx);
                    }
                    Ok(Step::Ask(question)) => {
                        dialog.turn_to(Page::Ask(dialog::Ask::new(name, provider, question)));
                    }
                    // The page before keeps its input, so the step can be retried.
                    Err(e) => {
                        dialog.turn_to(back.with_error(e));
                        this.load_cloud(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Refreshes the accounts, then connects and opens `name`.
    fn load_cloud_then_open(&mut self, name: String, cx: &mut Context<Self>) {
        let (pane, generation) = (self.pane_id, self.pane.generation());
        self.reload_accounts(Some((name, pane, generation)), cx);
    }
}

/// Blocking: creates `name` unless rclone already has an account by that
/// name, checked here because the list the dialog showed may be stale.
/// `secret` is the WebDAV password, or empty.
pub(super) fn start_setup(
    rclone: &Rclone,
    name: &str,
    provider: rclone::Provider,
    params: &[(String, String)],
    secret: &str,
    job: &Arc<Job>,
) -> Result<Step, String> {
    let taken: Vec<String> = rclone.list()?.into_iter().map(|(n, _)| n).collect();
    if let Some(problem) = rclone::name_problem(name, &taken) {
        return Err(problem.into());
    }
    let params: Vec<(&str, &str)> = params
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    rclone.create(name, provider, &params, secret, job)
}
