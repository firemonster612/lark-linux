//! Background tasks for the account and item menus.
use super::*;
use gpui::ClipboardItem;
use std::path::Path;

#[derive(Clone)]
pub(in crate::ui) enum Action {
    Link(bool),
    Web(bool),
    Native(String),
    Exclude(bool),
    Pin,
    Sync(offline::Pin),
    Release(offline::Pin),
}

enum Outcome {
    Message(&'static str),
    Link(String, bool),
    Web(String, Option<&'static str>),
    Reload(String),
}

fn perform(action: Action, target: Target, rc: Option<Rclone>) -> Result<Outcome, String> {
    let rclone = rc.as_ref().ok_or(rclone::NOT_INSTALLED);
    match action {
        Action::Web(history) => {
            let (url, note) = target.web(rc.as_ref(), history)?;
            Ok(Outcome::Web(url, note))
        }
        Action::Native(verb) => {
            dropbox::Client::connect()?.invoke(&target.path(), &verb)?;
            Ok(Outcome::Message("Sent to Dropbox"))
        }
        Action::Exclude(exclude) => {
            dropbox::Client::connect()?.exclude(&target.path(), exclude)?;
            Ok(Outcome::Reload("Dropbox selective sync updated".into()))
        }
        Action::Link(expires) => Ok(Outcome::Link(target.link(rclone?, expires)?, expires)),
        Action::Pin | Action::Sync(_) | Action::Release(_) => {
            let rc = rclone?;
            // Before the queue: a file closed in between is queued by then.
            let local = match &action {
                Action::Sync(pin) | Action::Release(pin) => Some(pin.local()),
                _ => None,
            };
            let edited = |path: &PathBuf| control::open_for_writing(path);
            if edited(&target.path()) || local.as_ref().is_some_and(edited) {
                return Err("Close the files you are editing in this item first.".into());
            }
            if control::Queue::read(&target.account.name)?.pending(Path::new(&target.relative)) {
                return Err("Wait for uploads to finish first.".into());
            }
            match action {
                Action::Pin => {
                    offline::Pin::make(rc, &target)?;
                    Ok(Outcome::Reload("Available offline".into()))
                }
                Action::Sync(pin) => {
                    pin.sync(rc)?;
                    Ok(Outcome::Reload("Offline copy synced".into()))
                }
                Action::Release(pin) => pin.release(rc).map(Outcome::Reload),
                _ => unreachable!(),
            }
        }
    }
}

impl Cloud {
    pub(in crate::ui) fn paused(&self, name: &str) -> Option<bool> {
        self.paused.get(name).copied()
    }

    pub(in crate::ui) fn offline_path(&self, path: &Path) -> Option<PathBuf> {
        let target = self.target(path, false)?;
        let pin = self.pins.iter().find(|p| p.matches(&target))?;
        let tail = Path::new(&target.relative)
            .strip_prefix(&pin.relative)
            .ok()?;
        let mut local = pin.local();
        if !tail.as_os_str().is_empty() {
            local.push(tail);
        }
        Some(local)
    }
}

impl Browser {
    pub(in crate::ui) fn cloud_files(
        &self,
        files: Vec<PathBuf>,
    ) -> Vec<(PathBuf, Option<(Target, Rclone)>)> {
        files
            .into_iter()
            .map(|path| {
                let doc = self
                    .cloud
                    .target(&path, false)
                    .filter(Target::might_be_document)
                    .zip(self.cloud.rclone());
                (self.cloud.offline_path(&path).unwrap_or(path), doc)
            })
            .collect()
    }

    pub(in crate::ui) fn cloud_action(
        &mut self,
        target: Target,
        action: Action,
        cx: &mut Context<Self>,
    ) {
        let name = target.account.name.clone();
        let working = matches!(
            action,
            Action::Pin | Action::Sync(_) | Action::Release(_) | Action::Exclude(_)
        );
        if working && !self.cloud.busy.insert(name.clone()) {
            return;
        }
        let rc = self.cloud.rclone();
        cx.notify();
        self.run(
            move || perform(action, target, rc),
            move |b, result, cx| {
                if working {
                    b.cloud.busy.remove(&name);
                }
                match result {
                    Err(e) => b.show_notice(e, true, cx),
                    Ok(Outcome::Web(url, note)) => {
                        cx.open_url(&url);
                        if let Some(text) = note {
                            b.show_notice(text.into(), false, cx);
                        }
                    }
                    Ok(Outcome::Link(url, expires)) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(url));
                        let message = if expires {
                            "Link copied. Verify expiry with the provider before sharing."
                        } else {
                            "Public link copied"
                        };
                        b.show_notice(message.into(), false, cx);
                    }
                    Ok(Outcome::Reload(text)) => {
                        b.load_cloud(cx);
                        b.show_notice(text, false, cx);
                    }
                    Ok(Outcome::Message(text)) => b.show_notice(text.into(), false, cx),
                }
                cx.notify();
            },
            cx,
        )
    }

    pub(in crate::ui) fn manage_cloud(
        &mut self,
        name: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_cloud_dialog(
            Page::Accounts {
                confirm: None,
                highlight: Some(name),
            },
            w,
            cx,
        );
    }

    pub(in crate::ui) fn change_google_place(
        &mut self,
        name: String,
        group: Group,
        cx: &mut Context<Self>,
    ) {
        if self.cloud.accounts.iter().any(|a| {
            a.view
                .as_ref()
                .is_some_and(|v| v.parent == name && v.group == group)
                && (a.mount.is_some() || self.cloud.pins.iter().any(|pin| pin.account == a.name))
        }) {
            return self.show_notice(
                "Release offline copies and disconnect this place before hiding it.".into(),
                true,
                cx,
            );
        }
        self.run(
            move || google::toggle(name, group),
            |b, result, cx| match result {
                Ok(()) => b.load_cloud(cx),
                Err(e) => b.show_notice(e, true, cx),
            },
            cx,
        )
    }

    pub(in crate::ui) fn pause_cloud(&mut self, name: String, pause: bool, cx: &mut Context<Self>) {
        let key = name.clone();
        self.run(
            move || control::throttle(&key, pause),
            move |b, result, cx| match result {
                Ok(()) => {
                    b.cloud.paused.insert(name, pause);
                    let text = if pause {
                        "Uploads limited to 1 byte/s"
                    } else {
                        "Uploads resumed"
                    };
                    b.show_notice(text.into(), false, cx);
                }
                Err(e) => b.show_notice(e, true, cx),
            },
            cx,
        );
    }

    pub(super) fn cloud_details(&mut self, serial: u64, cx: &mut Context<Self>) {
        self.cloud.paused.clear();
        self.cloud.excluded.clear();
        self.cloud.selective = false;
        for account in self.cloud.accounts.clone() {
            if account.native() {
                self.run(
                    || dropbox::Client::connect()?.excluded(),
                    move |b, paths, cx| {
                        if b.cloud.serial == serial {
                            if let Ok(paths) = paths {
                                b.cloud.excluded = paths;
                                b.cloud.selective = true;
                                cx.notify();
                            }
                        }
                    },
                    cx,
                );
                continue;
            }
            let Some(rc) = self.cloud.rclone() else {
                continue;
            };
            if account.provider().is_none() {
                continue;
            }
            if account.provider() == Some(Provider::Drive) {
                for (name, group) in self
                    .cloud
                    .groups
                    .clone()
                    .into_iter()
                    .filter(|(n, _)| *n == account.name)
                {
                    let r = rc.clone();
                    let parent = name.clone();
                    self.run(
                        move || {
                            let table = mounts::table();
                            google::views(&r, &name, group).map(|views| {
                                views
                                    .into_iter()
                                    .map(|v| google::account(v, &table))
                                    .collect::<Vec<_>>()
                            })
                        },
                        move |b, result, cx| {
                            if b.cloud.serial != serial {
                                return;
                            }
                            match result {
                                Ok(views) => {
                                    let Some(index) =
                                        b.cloud.accounts.iter().position(|a| a.name == parent)
                                    else {
                                        return;
                                    };
                                    for a in views.into_iter().rev() {
                                        if b.cloud.account(&a.name).is_none() {
                                            b.check_pause(&a, cx);
                                            b.cloud.accounts.insert(index + 1, a);
                                        }
                                    }
                                    cx.notify();
                                }
                                Err(e) => b.show_notice(e, true, cx),
                            }
                        },
                        cx,
                    );
                }
            }
            self.check_pause(&account, cx);
            let name = account.name.clone();
            self.run(
                move || control::space(&rc, &account),
                move |b, space, cx| {
                    if b.cloud.serial != serial {
                        return;
                    }
                    if let Some(space) = space {
                        b.cloud.space.insert(name, space);
                    } else {
                        b.cloud.space.remove(&name);
                    }
                    cx.notify();
                },
                cx,
            );
        }
    }

    fn check_pause(&mut self, account: &Account, cx: &mut Context<Self>) {
        if !account.owned {
            return;
        }
        let serial = self.cloud.serial;
        let name = account.name.clone();
        let key = name.clone();
        self.run(
            move || control::paused(&key),
            move |b, paused, cx| {
                if b.cloud.serial == serial {
                    if let Some(paused) = paused {
                        b.cloud.paused.insert(name, paused);
                        cx.notify();
                    }
                }
            },
            cx,
        );
    }
}

pub(in crate::ui) fn open_file(
    path: &Path,
    document: &Option<(Target, Rclone)>,
    open: fn(&Path) -> bool,
) -> bool {
    if let Some((target, rc)) = document {
        match target.google_document(rc) {
            Ok(Some(url)) => return open(Path::new(&url)),
            Ok(None) => {}
            Err(_) => return false,
        }
    }
    open(path)
}

pub(in crate::ui) fn verbs(path: &Path) -> Vec<Verb> {
    dropbox::Client::connect()
        .and_then(|mut c| c.options(path))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_actions_refuse_a_file_still_being_written() {
        let mount = tempfile::tempdir().unwrap();
        let account = Account {
            name: "lark-test-open".into(),
            kind: "drive".into(),
            mount: Some(mount.path().into()),
            owned: true,
            view: None,
        };
        let target = account.target(&mount.path().join("draft"), false).unwrap();
        let _writer = std::fs::File::create(target.path()).unwrap();
        let rc = Rclone {
            bin: "/nonexistent/rclone".into(),
            config: None,
        };
        let error = perform(Action::Pin, target, Some(rc)).err().unwrap();
        assert!(error.contains("Close the files"), "{error}");
    }
}
