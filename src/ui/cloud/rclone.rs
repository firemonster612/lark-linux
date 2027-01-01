//! Blocking calls to the rclone command line. Lark never reads rclone's
//! config file or its output beyond what these functions parse: account
//! names, types, setup questions and error lines. Tokens stay with rclone.
//! Passwords reach rclone over a private socket (see `Rclone::rc`), never as
//! arguments, which any local user can read in the process list.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

mod output;
pub use output::{friendly, spawn_error, NOT_INSTALLED};
use output::{parse_remotes, parse_step, rc_reply, sign_in_link};

/// A cloud service Lark can set up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Drive,
    OneDrive,
    Dropbox,
    WebDav,
}

impl Provider {
    pub const ALL: [Provider; 4] = [
        Provider::Drive,
        Provider::OneDrive,
        Provider::Dropbox,
        Provider::WebDav,
    ];

    /// The rclone backend name.
    pub fn kind(self) -> &'static str {
        match self {
            Provider::Drive => "drive",
            Provider::OneDrive => "onedrive",
            Provider::Dropbox => "dropbox",
            Provider::WebDav => "webdav",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Provider::Drive => "Google Drive",
            Provider::OneDrive => "OneDrive",
            Provider::Dropbox => "Dropbox",
            Provider::WebDav => "WebDAV",
        }
    }

    /// The first remote name offered for a new account.
    pub fn default_name(self) -> &'static str {
        match self {
            Provider::Drive => "gdrive",
            Provider::OneDrive => "onedrive",
            Provider::Dropbox => "dropbox",
            Provider::WebDav => "webdav",
        }
    }

    /// Whether setup signs in through the browser.
    pub fn oauth(self) -> bool {
        self != Provider::WebDav
    }
}

/// The label for an rclone backend, which may be one Lark cannot set up.
pub fn kind_label(kind: &str) -> String {
    Provider::ALL
        .into_iter()
        .find(|p| p.kind() == kind)
        .map_or_else(|| kind.to_string(), |p| p.label().to_string())
}

/// An rclone setup question, such as which OneDrive drive to use.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub state: String,
    pub help: String,
    pub default: String,
    /// Values with their descriptions.
    pub choices: Vec<(String, String)>,
    pub password: bool,
    /// rclone rejected the last answer with this.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Done,
    Ask(Question),
}

/// A running rclone process the UI can cancel. While it runs, `link` holds
/// the sign-in address rclone printed, for when no browser opened.
#[derive(Default)]
pub struct Job {
    child: Mutex<Option<Child>>,
    cancelled: AtomicBool,
    link: Mutex<Option<String>>,
}

impl Job {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(child) = self.child.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn link(&self) -> Option<String> {
        self.link.lock().unwrap().clone()
    }

    /// Keeps `child` where `cancel` can kill it.
    fn hold(&self, child: Child) {
        *self.child.lock().unwrap() = Some(child);
        if self.cancelled() {
            self.cancel();
        }
    }

    fn wait(&self, child: Child) -> std::io::Result<ExitStatus> {
        self.hold(child);
        loop {
            let polled = self.child.lock().unwrap().as_mut().map(Child::try_wait);
            match polled.expect("child is held until it exits")? {
                Some(status) => {
                    self.child.lock().unwrap().take();
                    return Ok(status);
                }
                None => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    }
}

/// True for environment variables rclone may inherit. Other `RCLONE_*`
/// options could change how offline copies sync or verify.
fn inherited(key: &[u8]) -> bool {
    !key.starts_with(b"RCLONE_")
        || [
            b"RCLONE_CONFIG".as_slice(),
            b"RCLONE_CONFIG_PASS",
            b"RCLONE_PASSWORD_COMMAND",
        ]
        .contains(&key)
}

pub const CANCELLED: &str = "Sign-in canceled.";

#[derive(Clone)]
pub struct Rclone {
    pub bin: PathBuf,
    /// A config file other than rclone's default, for tests.
    pub config: Option<PathBuf>,
}

impl Rclone {
    /// The rclone on `PATH`, or `None` when it is not installed.
    pub fn system() -> Option<Self> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|dir| dir.join("rclone"))
            .find(|p| p.is_file())
            .map(|bin| Rclone { bin, config: None })
    }

    pub fn command(&self) -> Command {
        let mut cmd = Command::new(&self.bin);
        cmd.env_clear()
            .envs(std::env::vars_os().filter(|(name, _)| inherited(name.as_encoded_bytes())));
        if let Some(config) = &self.config {
            cmd.arg("--config").arg(config);
        }
        cmd.stdin(Stdio::null());
        cmd
    }

    /// Saved accounts as (name, backend), in rclone's order.
    pub fn list(&self) -> Result<Vec<(String, String)>, String> {
        let out = self.run(&["listremotes", "--long"], None)?;
        Ok(parse_remotes(&out))
    }

    /// Starts setting up `name`. OAuth providers open the browser and wait
    /// for the sign-in, which `job` can cancel. A non-empty `secret` is the
    /// WebDAV password, which rclone obscures before saving it.
    pub fn create(
        &self,
        name: &str,
        provider: Provider,
        params: &[(&str, &str)],
        secret: &str,
        job: &Arc<Job>,
    ) -> Result<Step, String> {
        if !secret.is_empty() {
            let mut parameters: serde_json::Map<String, serde_json::Value> = params
                .iter()
                .map(|(k, v)| (k.to_string(), (*v).into()))
                .collect();
            parameters.insert("pass".into(), secret.into());
            let body = serde_json::json!({
                "name": name,
                "type": provider.kind(),
                "parameters": parameters,
                "opt": {"obscure": true, "nonInteractive": true},
            });
            return parse_step(&self.rc("config/create", &body, job)?);
        }
        let mut args = vec![
            "config".to_string(),
            "create".into(),
            name.into(),
            provider.kind().into(),
        ];
        if provider.oauth() {
            args.push("config_is_local=true".into());
        }
        args.extend(params.iter().map(|(k, v)| format!("{k}={v}")));
        args.push("--non-interactive".into());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        parse_step(&self.run(&args, Some(job))?)
    }

    /// Answers the question `state` asked while setting up `name`. rclone
    /// takes a `password` answer in the clear, so it goes over the socket.
    pub fn answer(
        &self,
        name: &str,
        state: &str,
        result: &str,
        password: bool,
        job: &Arc<Job>,
    ) -> Result<Step, String> {
        if password {
            let body = serde_json::json!({
                "name": name,
                "parameters": {},
                "opt": {"continue": true, "state": state, "result": result, "nonInteractive": true},
            });
            return parse_step(&self.rc("config/update", &body, job)?);
        }
        let args = [
            "config",
            "update",
            name,
            "--continue",
            "--state",
            state,
            "--result",
            result,
            "--non-interactive",
        ];
        parse_step(&self.run(&args, Some(job))?)
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        self.run(&["config", "delete", name], None).map(drop)
    }

    /// Sends one remote-control call to a short-lived `rclone rcd` that
    /// listens only on a Unix socket in a new owner-only folder, and returns
    /// the reply's JSON. `job` can cancel it.
    fn rc(&self, path: &str, body: &serde_json::Value, job: &Arc<Job>) -> Result<String, String> {
        let dir = PrivateDir::new()?;
        let socket = dir.0.join("rc.sock");
        let child = self
            .command()
            .arg("rcd")
            .arg(format!("--rc-addr=unix://{}", socket.display()))
            .arg("--rc-no-auth")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| spawn_error(&e))?;
        job.hold(child);
        let call = || -> Result<String, String> {
            let started = std::time::Instant::now();
            let stream = loop {
                if let Ok(stream) = UnixStream::connect(&socket) {
                    break stream;
                }
                let exited = job.child.lock().unwrap().as_mut().map(Child::try_wait);
                if !matches!(exited, Some(Ok(None))) || started.elapsed().as_secs() >= 10 {
                    return Err("rclone's setup helper did not start.".into());
                }
                std::thread::sleep(Duration::from_millis(50));
            };
            post(stream, path, body, Duration::from_secs(120))
        };
        let reply = call();
        if let Some(mut child) = job.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if job.cancelled() {
            return Err(CANCELLED.into());
        }
        reply
    }

    /// Runs rclone to completion and returns its stdout, or a friendly error
    /// from its stderr.
    fn run(&self, args: &[&str], job: Option<&Arc<Job>>) -> Result<String, String> {
        let mut cmd = self.command();
        cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| spawn_error(&e))?;
        let (out_tx, out_rx) = mpsc::channel();
        let mut stdout = child.stdout.take().expect("piped");
        std::thread::spawn(move || {
            let mut out = String::new();
            let _ = stdout.read_to_string(&mut out);
            let _ = out_tx.send(out);
        });
        let (err_tx, err_rx) = mpsc::channel();
        let stderr = child.stderr.take().expect("piped");
        let watcher = job.cloned();
        std::thread::spawn(move || {
            let mut lines = Vec::new();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let (Some(job), Some(link)) = (&watcher, sign_in_link(&line)) {
                    *job.link.lock().unwrap() = Some(link);
                }
                lines.push(line);
            }
            let _ = err_tx.send(lines);
        });
        let status = match job {
            None => child.wait(),
            Some(job) => job.wait(child),
        }
        .map_err(|e| e.to_string())?;
        if job.is_some_and(|j| j.cancelled()) {
            return Err(CANCELLED.into());
        }
        // A helper rclone started, such as a browser, may hold the pipes open.
        let grace = Duration::from_secs(2);
        let out = out_rx.recv_timeout(grace).unwrap_or_default();
        let err = err_rx.recv_timeout(grace).unwrap_or_default();
        if status.success() {
            Ok(out)
        } else {
            Err(friendly(&err))
        }
    }
}

/// Sends one remote-control call to the rclone at the other end of `stream`
/// and returns the reply's JSON.
pub fn post(
    mut stream: UnixStream,
    path: &str,
    body: &serde_json::Value,
    timeout: Duration,
) -> Result<String, String> {
    let body = body.to_string();
    let request = format!(
        "POST /{path} HTTP/1.0\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let lost = |_| "rclone stopped answering.".to_string();
    stream.set_read_timeout(Some(timeout)).map_err(lost)?;
    stream.set_write_timeout(Some(timeout)).map_err(lost)?;
    stream.write_all(request.as_bytes()).map_err(lost)?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).map_err(lost)?;
    rc_reply(&reply)
}

/// A new folder only its owner can open, removed on drop.
struct PrivateDir(PathBuf);

impl PrivateDir {
    fn new() -> Result<Self, String> {
        use std::os::unix::fs::DirBuilderExt;
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = base.join(format!("lark-rclone-{}-{n}-{nanos}", std::process::id()));
        // Fails if anything already sits at `path`, so the folder is ours.
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| format!("Could not prepare rclone setup: {e}"))?;
        Ok(PrivateDir(path))
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join("rc.sock"));
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// Why `name` cannot be a new account, if it cannot.
pub fn name_problem(name: &str, taken: &[String]) -> Option<&'static str> {
    let ok_char = |c: char| c.is_alphanumeric() || " _-.+@".contains(c);
    if name.is_empty() {
        Some("Enter a name for the account.")
    } else if name.chars().count() > 48 {
        Some("Use a shorter name.")
    } else if !name.chars().all(ok_char) {
        Some("Use letters, digits, spaces and - _ . + @ in the name.")
    } else if name.starts_with(['-', ' ', '.']) || name.ends_with(' ') {
        Some("Start and end the name with a letter or digit.")
    } else if taken.iter().any(|t| t.eq_ignore_ascii_case(name)) {
        Some("An account with this name already exists.")
    } else {
        None
    }
}

/// `base`, or `base2`, `base3`... whichever is free.
pub fn free_name(base: &str, taken: &[String]) -> String {
    (1..)
        .map(|n| {
            if n == 1 {
                base.to_string()
            } else {
                format!("{base}{n}")
            }
        })
        .find(|n| name_problem(n, taken).is_none())
        .expect("a free name")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_inherits_only_rclone_config_environment() {
        for kept in [
            "HOME",
            "RCLONE_CONFIG",
            "RCLONE_CONFIG_PASS",
            "RCLONE_PASSWORD_COMMAND",
        ] {
            assert!(inherited(kept.as_bytes()), "{kept}");
        }
        for removed in [
            "RCLONE_SIZE_ONLY",
            "RCLONE_EXCLUDE",
            "RCLONE_RESYNC",
            "RCLONE_UNKNOWN",
            "RCLONE_CONFIG_DIR",
        ] {
            assert!(!inherited(removed.as_bytes()), "{removed}");
        }
    }

    /// Adds WebDAV accounts with a real rclone, wrapped to log every
    /// argument list, and checks no password reached one. Run with
    /// `LARK_TEST_RCLONE=<rclone> cargo test -- --ignored passwords_stay_off`.
    #[test]
    #[ignore = "needs rclone"]
    fn passwords_stay_off_the_command_line() {
        use std::os::unix::fs::PermissionsExt;
        let real = std::env::var("LARK_TEST_RCLONE").expect("LARK_TEST_RCLONE");
        let dir = std::env::temp_dir().join(format!("lark-rclone-argv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("argv.log");
        let bin = dir.join("rclone");
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> '{}'\nexec '{real}' \"$@\"\n",
            log.display()
        );
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = dir.join("rclone.conf");
        let rclone = Rclone {
            bin,
            config: Some(config.clone()),
        };
        let job = Arc::new(Job::default());
        let pass_of = |remote: &str| {
            let conf = std::fs::read_to_string(&config).unwrap();
            let section = conf
                .split(&format!("[{remote}]"))
                .nth(1)
                .unwrap()
                .to_string();
            section
                .lines()
                .find_map(|l| l.strip_prefix("pass = ").map(String::from))
                .unwrap()
        };

        // The form's password, sent with the new account.
        let params = [
            ("url", "http://127.0.0.1:1"),
            ("vendor", "other"),
            ("user", "ada"),
        ];
        let step = rclone.create("dav", Provider::WebDav, &params, "s3cret", &job);
        assert_eq!(step, Ok(Step::Done));
        let saved = pass_of("dav");
        assert!(!saved.is_empty() && saved != "s3cret");

        // A password rclone asks for during setup.
        let mut step = parse_step(
            &rclone
                .run(
                    &[
                        "config",
                        "create",
                        "asked",
                        "webdav",
                        "url=http://127.0.0.1:1",
                    ]
                    .into_iter()
                    .chain(["--all", "--non-interactive"])
                    .collect::<Vec<_>>(),
                    None,
                )
                .unwrap(),
        );
        let mut asked = false;
        while let Ok(Step::Ask(q)) = step {
            let answer = if q.password { "hunter2" } else { "" };
            asked |= q.password;
            step = rclone.answer("asked", &q.state, answer, q.password, &job);
        }
        assert_eq!(step, Ok(Step::Done));
        assert!(asked, "rclone asked for no password");
        // rclone saves an answer given with `--continue` as is, here in the
        // clear, through the command line too; Lark only has to deliver it.
        assert_eq!(pass_of("asked"), "hunter2");

        let argv = std::fs::read_to_string(&log).unwrap();
        assert!(argv.contains(" rcd "), "{argv}");
        for secret in ["s3cret", "hunter2", &saved] {
            assert!(
                !argv.contains(secret),
                "{secret} on a command line:\n{argv}"
            );
        }
        let base =
            std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let left = format!("lark-rclone-{}-", std::process::id());
        assert!(std::fs::read_dir(base).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(&left)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn checks_names() {
        let taken = vec!["gdrive".to_string()];
        assert!(name_problem("GDrive", &taken).is_some());
        assert!(name_problem("work/drive", &taken).is_some());
        assert!(name_problem("-x", &taken).is_some());
        assert_eq!(name_problem("Work Drive", &taken), None);
        assert_eq!(free_name("gdrive", &taken), "gdrive2");
    }
}
