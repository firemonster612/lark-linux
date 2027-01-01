//! Cloud accounts through rclone: Google Drive, OneDrive, Dropbox and WebDAV.
//!
//! rclone owns sign-in and stores every token and password; Lark runs its
//! official setup flow and shows the questions rclone asks. Connecting mounts
//! an account at `~/Cloud/<name>` (see `mounts`). All rclone calls run on the
//! background executor.

mod actions;
mod badge;
mod control;
mod dialog;
mod dropbox;
mod google;
mod mounts;
mod offline;
mod rclone;
mod service;
mod setup;
mod sidebar;

pub(super) use actions::{open_file, verbs, Action};
pub(super) use dropbox::Verb;
pub(super) use google::Group;
pub(super) use rclone::Provider;
pub(super) use service::Target;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui::{Context, Window};

use crate::browse::pane::Pick;
use crate::browse::places::{self, Place};

use super::browser::Browser;
use super::panes::PaneId;
use dialog::{Dialog, Page};
use rclone::Rclone;

#[derive(Default)]
pub(super) struct Cloud {
    /// `None` until the first load, then whether rclone is installed.
    rclone: Option<Option<Rclone>>,
    accounts: Vec<Account>,
    /// Why the last account list failed.
    error: Option<String>,
    /// Accounts connecting, disconnecting or being removed.
    busy: HashSet<String>,
    dialog: Option<Dialog>,
    status: HashMap<PathBuf, badge::Status>,
    paused: HashMap<String, bool>,
    space: HashMap<String, control::Space>,
    pub(super) pins: Vec<offline::Pin>,
    pub(super) groups: Vec<(String, Group)>,
    pub(super) excluded: Vec<PathBuf>,
    pub(super) selective: bool,
    serial: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Account {
    pub name: String,
    /// The rclone backend, such as `drive`.
    kind: String,
    pub mount: Option<PathBuf>,
    /// Lark made the mount, so Disconnect may undo it.
    pub owned: bool,
    view: Option<google::View>,
}

impl Cloud {
    pub(super) fn dialog_open(&self) -> bool {
        self.dialog.as_ref().is_some_and(|d| d.modal.is_open())
    }

    /// Connected accounts as breadcrumb roots, named after the account.
    pub(super) fn roots(&self) -> Vec<Place> {
        self.accounts
            .iter()
            .filter_map(|a| {
                Some(Place {
                    label: a.name.clone(),
                    path: a.mount.clone()?,
                    icon: "cloud",
                })
            })
            .collect()
    }

    fn rclone(&self) -> Option<Rclone> {
        self.rclone.clone().flatten()
    }

    fn names(&self) -> Vec<String> {
        self.accounts.iter().map(|a| a.name.clone()).collect()
    }

    pub(super) fn account(&self, name: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.name == name)
    }
}

/// Accounts with their mounts. A mount at Lark's own folder wins over one the
/// user made elsewhere.
fn join_mounts(
    remotes: Vec<(String, String)>,
    table: &[(String, PathBuf)],
    base: &std::path::Path,
) -> Vec<Account> {
    remotes
        .into_iter()
        .map(|(name, kind)| {
            let own = base.join(&name);
            let mounted: Vec<&PathBuf> = table
                .iter()
                .filter(|(n, _)| *n == name)
                .map(|(_, p)| p)
                .collect();
            let mount = mounted.iter().find(|p| ***p == own).or(mounted.first());
            let mount = mount.map(|p| (*p).clone());
            let owned = mount.as_ref() == Some(&own);
            Account {
                name,
                kind,
                mount,
                owned,
                view: None,
            }
        })
        .collect()
}

/// Native Dropbox is independent of rclone, even when listing remotes fails.
fn scan() -> (Option<Rclone>, Result<Vec<Account>, String>) {
    let rc = Rclone::system();
    let native = dropbox::accounts();
    let mut accounts = match &rc {
        Some(r) => match r.list() {
            Ok(remotes) => join_mounts(remotes, &mounts::table(), &mounts::base()),
            Err(e) if native.is_empty() => return (rc, Err(e)),
            Err(_) => Vec::new(),
        },
        None => Vec::new(),
    };
    for mut a in native {
        let base = a.name.clone();
        let mut n = 1;
        while accounts.iter().any(|other| other.name == a.name) {
            a.name = format!("{base} (desktop {n})");
            n += 1;
        }
        accounts.push(a);
    }
    (rc, Ok(accounts))
}

impl Browser {
    pub(super) fn load_cloud(&mut self, cx: &mut Context<Self>) {
        self.reload_accounts(None, cx);
    }

    fn reload_accounts(&mut self, open: Option<(String, PaneId, u64)>, cx: &mut Context<Self>) {
        self.cloud.serial += 1;
        let serial = self.cloud.serial;
        self.run(
            || (scan(), google::groups(), offline::load()),
            move |this, ((rc, accounts), groups, pins), cx| {
                if this.cloud.serial != serial {
                    return;
                }
                this.cloud.rclone = Some(rc);
                this.cloud.groups = groups;
                this.cloud.pins = pins;
                match accounts {
                    Ok(accounts) => {
                        this.cloud.accounts = accounts;
                        this.cloud.error = None;
                        this.cloud_details(serial, cx);
                    }
                    Err(e) => this.cloud.error = Some(e),
                }
                if let Some((name, pane, generation)) = open {
                    this.cloud_open_in(name, pane, generation, cx);
                }
                cx.notify();
            },
            cx,
        );
    }

    /// Opens the account's files, mounting it first when needed.
    pub(super) fn cloud_open(&mut self, name: String, cx: &mut Context<Self>) {
        let (pane, generation) = (self.pane_id, self.pane.generation());
        self.cloud_open_in(name, pane, generation, cx);
    }

    /// Opens the account in `pane`, unless that pane has opened another
    /// folder since `generation`.
    fn cloud_open_in(
        &mut self,
        name: String,
        pane: PaneId,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(account) = self.cloud.account(&name) else {
            return;
        };
        if let Some(dir) = account.mount.clone() {
            self.navigate_unless_moved(pane, generation, dir, cx);
            return;
        }
        let Some(rclone) = self.cloud.rclone() else {
            return self.show_notice(rclone::NOT_INSTALLED.into(), true, cx);
        };
        let source = account.remote();
        if !self.cloud.busy.insert(name.clone()) {
            return;
        }
        cx.notify();
        let dir = mounts::base().join(&name);
        cx.spawn(async move |this, cx| {
            let (target, remote) = (dir.clone(), name.clone());
            let result = cx
                .background_executor()
                .spawn(async move { mounts::mount(&rclone, &remote, &source, &target) })
                .await;
            this.update(cx, |this, cx| {
                this.cloud.busy.remove(&name);
                match result {
                    Ok(()) => this.navigate_unless_moved(pane, generation, dir, cx),
                    Err(e) => this.show_notice(e, true, cx),
                }
                this.load_cloud(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Unmounts an account Lark mounted, first leaving its folders.
    pub(super) fn cloud_disconnect(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(dir) = self
            .cloud
            .account(&name)
            .filter(|a| a.owned)
            .and_then(|a| a.mount.clone())
        else {
            return;
        };
        if !self.cloud.busy.insert(name.clone()) {
            return;
        }
        let key = name.clone();
        let home = places::home();
        for id in self.pane_ids() {
            self.with_pane(id, |this| {
                if this.pane.dir.starts_with(&dir) {
                    this.navigate(home.clone(), Pick::Nothing, cx);
                }
            });
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if control::Queue::read(&key).is_ok_and(|q| q.pending(std::path::Path::new("")))
                    {
                        return Err("Wait for pending uploads before disconnecting.".into());
                    }
                    mounts::unmount(&dir)
                })
                .await;
            this.update(cx, |this, cx| {
                this.cloud.busy.remove(&name);
                if let Err(e) = result {
                    this.show_notice(e, true, cx);
                }
                this.load_cloud(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Removes a disconnected account from rclone. The files in the cloud stay.
    fn cloud_remove(&mut self, name: String, cx: &mut Context<Self>) {
        let (Some(rclone), Some(account)) = (self.cloud.rclone(), self.cloud.account(&name)) else {
            return;
        };
        if account.native() || account.is_view() {
            return;
        }
        if self
            .cloud
            .pins
            .iter()
            .any(|p| p.account == name || p.remote.starts_with(&format!("{name},")))
        {
            return self.show_notice(
                "Sync and release offline copies before removing this account.".into(),
                true,
                cx,
            );
        }
        if account.mount.is_some()
            || self
                .cloud
                .accounts
                .iter()
                .any(|a| a.mount.is_some() && a.view.as_ref().is_some_and(|v| v.parent == name))
        {
            return self.show_notice(
                format!("Disconnect {name} and its places before removing it."),
                true,
                cx,
            );
        }
        if !self.cloud.busy.insert(name.clone()) {
            return;
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let gone = name.clone();
            let result = cx
                .background_executor()
                .spawn(async move { rclone.delete(&gone) })
                .await;
            this.update(cx, |this, cx| {
                this.cloud.busy.remove(&name);
                match result {
                    Ok(()) => this.show_notice(format!("Removed {name}"), false, cx),
                    Err(e) => this.show_notice(e, true, cx),
                }
                this.load_cloud(cx);
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::rclone::{Job, Step};
    use super::setup::start_setup;
    use super::*;
    use std::path::Path;
    use std::sync::Arc;

    /// A stand-in rclone in a fresh folder, running the shell `body`. Its
    /// `--config` points into the same folder.
    fn fake_rclone(test: &str, body: &str) -> (Rclone, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("lark-cloud-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("rclone");
        std::fs::write(
            &bin,
            format!("#!/bin/sh\ncd \"$(dirname \"$0\")\"\n{body}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = Some(dir.join("rclone.conf"));
        (Rclone { bin, config }, dir)
    }

    #[test]
    fn setup_rechecks_names_the_dialog_did_not_know() {
        // The dialog loaded before someone added "GDrive" outside Lark.
        let script = r#"case "$*" in
            *listremotes*) printf 'GDrive:  drive\n' ;;
            *"config create"*) echo "$*" > created; echo '{"State":"","Option":null}' ;;
        esac"#;
        let (rclone, dir) = fake_rclone("stale", script);
        let job = Arc::new(Job::default());
        let result = start_setup(&rclone, "gdrive", rclone::Provider::Drive, &[], "", &job);
        assert_eq!(
            result,
            Err("An account with this name already exists.".into())
        );
        assert!(
            !dir.join("created").exists(),
            "must not touch the existing account"
        );

        let result = start_setup(&rclone, "work", rclone::Provider::Drive, &[], "", &job);
        assert_eq!(result, Ok(Step::Done));
        let call = std::fs::read_to_string(dir.join("created")).unwrap();
        assert!(call.contains("--config") && call.contains("config create work drive"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancel_stops_a_waiting_sign_in() {
        let script = "echo 'ERROR : please go to the following link: \
            http://127.0.0.1:53682/auth?state=abc' >&2\nexec sleep 30";
        let (rclone, dir) = fake_rclone("cancel", script);
        let job = Arc::new(Job::default());
        let worker = {
            let job = job.clone();
            std::thread::spawn(move || {
                rclone.create("box", rclone::Provider::Dropbox, &[], "", &job)
            })
        };
        let started = std::time::Instant::now();
        while job.link().is_none() && started.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(
            job.link().as_deref(),
            Some("http://127.0.0.1:53682/auth?state=abc")
        );
        job.cancel();
        assert_eq!(worker.join().unwrap(), Err(rclone::CANCELLED.into()));
        assert!(started.elapsed().as_secs() < 5);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Sets up, mounts, reads and unmounts a WebDAV account with a real
    /// rclone and a throwaway config. Serve a folder holding `hello.txt`:
    /// `rclone serve webdav DIR --addr 127.0.0.1:18080 --user ada --pass s3cret`,
    /// then run with `LARK_TEST_RCLONE=<rclone> cargo test -- --ignored real_rclone`.
    #[test]
    #[ignore = "needs rclone, FUSE and a local WebDAV server"]
    fn real_rclone_webdav_round_trip() {
        let bin = PathBuf::from(std::env::var("LARK_TEST_RCLONE").expect("LARK_TEST_RCLONE"));
        let dir = std::env::temp_dir().join(format!("lark-cloud-real-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rclone = Rclone {
            bin,
            config: Some(dir.join("rclone.conf")),
        };
        let job = Arc::new(Job::default());
        let params = vec![
            ("url".to_string(), "http://127.0.0.1:18080".to_string()),
            ("vendor".to_string(), "other".to_string()),
            ("user".to_string(), "ada".to_string()),
        ];
        let step = start_setup(
            &rclone,
            "dav",
            rclone::Provider::WebDav,
            &params,
            "s3cret",
            &job,
        );
        assert_eq!(step, Ok(Step::Done));
        assert_eq!(
            rclone.list().unwrap(),
            vec![("dav".into(), "webdav".into())]
        );

        let base = dir.join("Cloud");
        let target = base.join("dav");
        mounts::mount(&rclone, "dav", "dav:", &target).unwrap();
        let accounts = join_mounts(rclone.list().unwrap(), &mounts::table(), &base);
        assert!(accounts[0].owned, "{accounts:?}");
        assert_eq!(
            std::fs::read_to_string(target.join("hello.txt")).unwrap(),
            "hello\n"
        );
        let queue = control::Queue::read("dav").unwrap();
        assert!(!queue.pending(Path::new("")), "an idle mount is not busy");
        assert_eq!(control::paused("dav"), Some(false));
        for pause in [true, false] {
            control::throttle("dav", pause).unwrap();
            assert_eq!(control::paused("dav"), Some(pause));
        }

        let draft = target.join("draft.txt");
        let mut writer = std::fs::File::create(&draft).unwrap();
        std::io::Write::write_all(&mut writer, b"edit").unwrap();
        assert!(control::open_for_writing(&draft));
        assert!(mounts::unmount(&target).unwrap_err().contains("still open"));
        drop(writer);
        while control::Queue::read("dav")
            .unwrap()
            .pending(Path::new("draft.txt"))
        {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        std::fs::remove_file(&draft).unwrap();
        mounts::unmount(&target).unwrap();
        assert!(!target.exists());
        assert!(mounts::table().iter().all(|(_, p)| *p != target));
        rclone.delete("dav").unwrap();
        assert!(rclone.list().unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn prefers_lark_mounts_and_keeps_user_mounts() {
        let base = Path::new("/home/u/Cloud");
        let remotes = vec![
            ("gdrive".to_string(), "drive".to_string()),
            ("box".to_string(), "dropbox".to_string()),
            ("dav".to_string(), "webdav".to_string()),
        ];
        let table = vec![
            ("gdrive".to_string(), PathBuf::from("/mnt/elsewhere")),
            ("gdrive".to_string(), PathBuf::from("/home/u/Cloud/gdrive")),
            ("box".to_string(), PathBuf::from("/media/box")),
        ];
        let accounts = join_mounts(remotes, &table, base);
        assert_eq!(
            accounts[0].mount,
            Some(PathBuf::from("/home/u/Cloud/gdrive"))
        );
        assert!(accounts[0].owned);
        assert_eq!(accounts[1].mount, Some(PathBuf::from("/media/box")));
        assert!(!accounts[1].owned);
        assert_eq!(accounts[2].mount, None);
        let cloud = Cloud {
            accounts,
            ..Default::default()
        };
        let roots = cloud.roots();
        assert_eq!(roots.len(), 2);
        assert_eq!(
            (roots[0].label.as_str(), roots[0].icon),
            ("gdrive", "cloud")
        );
    }
}
