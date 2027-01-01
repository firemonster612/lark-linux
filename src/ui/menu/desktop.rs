//! Hands items to desktop programs: the portal's Open With dialog, the
//! user's terminal and another Lark window. Each starts on a worker, and a
//! program that can't start shows a notice.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::*;

mod apps;
pub(super) use apps::Application;

pub(super) const FOLDER_TYPE: &str = "inode/directory";

impl Browser {
    /// The MIME types of the selected items, each once, in display order.
    pub(super) fn selected_types(&self) -> Vec<&'static str> {
        let mut types = Vec::new();
        for entry in self.pane.selected_entries() {
            let mime = if entry.is_dir {
                FOLDER_TYPE
            } else {
                mime_guess::from_path(&entry.path)
                    .first_raw()
                    .unwrap_or("application/octet-stream")
            };
            if !types.contains(&mime) {
                types.push(mime);
            }
        }
        types
    }

    /// Opens `dir` in a new Lark process.
    pub(in crate::ui) fn open_window(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.launch(
            "Lark",
            move || {
                let mut command = Command::new(crate::RUNNING_EXE);
                command.arg(dir);
                Ok(command)
            },
            cx,
        );
    }

    pub(super) fn load_open_with(
        &mut self,
        focus: FocusHandle,
        types: Vec<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.run(
            move || apps::discover(&types),
            move |this, apps, cx| {
                let Some(menu) = this.menu.as_mut().filter(|m| m.focus == focus) else {
                    return;
                };
                menu.apps = apps.into_iter().map(Rc::new).collect();
                cx.notify();
            },
            cx,
        );
    }

    /// The portal accepts one descriptor per request. Wait for the user
    /// before asking about the next file, and stop on Cancel.
    pub(super) fn open_with(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(choose_application(paths))
                .await;
            if let Err(e) = result {
                this.update(cx, |this, cx| {
                    this.show_notice(format!("Could not open the chooser. {e}"), true, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    /// The user's terminal in the selected folder, in the lead item's
    /// folder, or in the pane's folder when nothing is selected. See
    /// `Terminals` for how Lark picks the terminal.
    pub(in crate::ui) fn terminal_here(&mut self, cx: &mut Context<Self>) {
        let dir = match self.pane.lead_entry() {
            Some(lead) if lead.is_dir => lead.path.clone(),
            Some(lead) => lead
                .path
                .parent()
                .map_or_else(|| self.pane.dir.clone(), Path::to_path_buf),
            None => self.pane.dir.clone(),
        };
        self.launch(
            "a terminal",
            move || Terminals::from_env().launch_command(&dir, None),
            cx,
        );
    }

    pub(super) fn open_admin(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.single_lead().map(|e| e.path.clone()) else {
            return;
        };
        self.launch(
            "Dolphin",
            move || {
                let uri = url::Url::from_file_path(path).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "Invalid local path")
                })?;
                let mut command = Command::new("dolphin");
                command.arg(format!("admin:{}", uri.path()));
                Ok(command)
            },
            cx,
        );
    }

    /// Builds and starts a command on a worker. `name` fills the notice
    /// when it can't start.
    fn launch(
        &mut self,
        name: &'static str,
        command: impl FnOnce() -> io::Result<Command> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.run(
            move || command().and_then(spawn_reaped),
            move |this, result, cx| {
                if let Err(e) = result {
                    this.show_notice(format!("Couldn't open {name}: {e}"), true, cx);
                }
            },
            cx,
        );
    }
}

async fn choose_application(paths: Vec<PathBuf>) -> io::Result<()> {
    use ashpd::desktop::{open_uri::OpenFileRequest, ResponseError};
    for path in paths {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH)
            .open(&path)?;
        match OpenFileRequest::default()
            .ask(true)
            .send_file(&file)
            .await
            .and_then(|r| r.response())
        {
            Ok(()) => (),
            Err(ashpd::Error::Response(ResponseError::Cancelled)) => break,
            Err(_) => {
                // An unassociated type makes KIO show its own chooser.
                let mut chooser = Command::new("kioclient");
                chooser
                    .arg("exec")
                    .arg(&path)
                    .arg("application/x-lark-choose");
                if !command_succeeded(&mut chooser) {
                    let mut open = Command::new("xdg-open");
                    open.arg(path);
                    spawn_reaped(open)?;
                }
            }
        }
    }
    Ok(())
}

fn command_succeeded(command: &mut Command) -> bool {
    command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Starts `command` detached from Lark's output and waits for it on its own
/// thread, so a dialog left open holds no worker and leaves no zombie.
pub(in crate::ui) fn spawn_reaped(mut command: Command) -> io::Result<()> {
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Terminals that ignore the working directory Lark starts them in, such as
/// Ghostty or kitty handing the window to a running instance, with the flag
/// that names it. Matched against each program name in the command, so
/// `env … ghostty.appimage` and `flatpak run org.kde.konsole` count.
const WORKDIR_FLAGS: &[(&str, &str)] = &[
    ("ghostty", "--working-directory"),
    ("konsole", "--workdir"),
    ("gnome-terminal", "--working-directory"),
    ("ptyxis", "--working-directory"),
    ("kgx", "--working-directory"),
    ("xfce4-terminal", "--working-directory"),
    ("foot", "--working-directory"),
    ("alacritty", "--working-directory"),
    ("kitty", "--directory"),
];

/// Tried in order when nothing is configured.
const FALLBACK_TERMINALS: &[&str] = &[
    "konsole",
    "ptyxis",
    "gnome-terminal",
    "kgx",
    "xfce4-terminal",
    "alacritty",
    "kitty",
    "foot",
    "wezterm",
    "xterm",
];

/// Where the user's terminal is configured, read from the environment.
/// The first configured terminal whose program exists wins: Plasma's
/// TerminalService desktop entry, Plasma's TerminalApplication command,
/// `$TERMINAL`, `xdg-terminal-exec`, then a list of common terminals.
/// Commands are split into arguments and never pass through a shell.
struct Terminals {
    /// Config directories, most important first, holding `kdeglobals`.
    config_dirs: Vec<PathBuf>,
    /// Data directories, most important first, holding `applications/`.
    data_dirs: Vec<PathBuf>,
    terminal_var: Option<String>,
    path: Vec<PathBuf>,
}

impl Terminals {
    fn from_env() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        let home = dirs::home_dir().unwrap_or_default();
        let dirs = |home_var: &str, home_default: &str, var_name: &str, default: &str| {
            let mut dirs =
                vec![var(home_var).map_or_else(|| home.join(home_default), PathBuf::from)];
            let rest = var(var_name).unwrap_or_else(|| default.into());
            dirs.extend(std::env::split_paths(&rest));
            dirs
        };
        Terminals {
            config_dirs: dirs("XDG_CONFIG_HOME", ".config", "XDG_CONFIG_DIRS", "/etc/xdg"),
            data_dirs: dirs(
                "XDG_DATA_HOME",
                ".local/share",
                "XDG_DATA_DIRS",
                "/usr/local/share:/usr/share",
            ),
            terminal_var: std::env::var("TERMINAL")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            path: var("PATH").map_or_else(Vec::new, |p| std::env::split_paths(&p).collect()),
        }
    }

    /// The arguments that open the user's terminal in `dir`.
    fn launch_command(&self, dir: &Path, run: Option<&[OsString]>) -> io::Result<Command> {
        let argv = self.command(dir, run).ok_or_else(|| {
            io::Error::other("No terminal found. Choose one in System Settings or set $TERMINAL")
        })?;
        let mut command = Command::new(&argv[0]);
        command.args(&argv[1..]).current_dir(dir);
        Ok(command)
    }

    fn command(&self, dir: &Path, run: Option<&[OsString]>) -> Option<Vec<OsString>> {
        let plasma = |key| {
            self.config_dirs.iter().find_map(|d| {
                ini_value(
                    &fs::read_to_string(d.join("kdeglobals")).ok()?,
                    "General",
                    key,
                )
            })
        };
        let service = plasma("TerminalService").and_then(|id| self.desktop_exec(&id));
        let configured = [
            service,
            plasma("TerminalApplication").and_then(|exec| exec_args(&exec)),
            self.terminal_var.as_deref().and_then(shlex::split),
            Some(vec!["xdg-terminal-exec".into()]),
        ];
        let fallbacks = FALLBACK_TERMINALS.iter().map(|t| Some(vec![t.to_string()]));
        let args = configured
            .into_iter()
            .chain(fallbacks)
            .flatten()
            .find(|args| !args.is_empty() && self.programs_exist(args))?;
        let terminal = args
            .iter()
            .find_map(|arg| {
                let name = basename(arg);
                if name.contains("xfce4-terminal") {
                    Some(&["-x"][..])
                } else if name.contains("wezterm") {
                    Some(&["start", "--"][..])
                } else if ["gnome-terminal", "ptyxis", "kgx", "xdg-terminal-exec"]
                    .iter()
                    .any(|t| name.contains(t))
                {
                    Some(&["--"][..])
                } else {
                    None
                }
            })
            .unwrap_or(&["-e"]);
        let mut args = with_workdir(args, dir);
        if let Some(run) = run {
            args.extend(terminal.iter().map(OsString::from));
            args.extend_from_slice(run);
        }
        Some(args)
    }

    /// The Exec line of desktop entry `id`, as arguments.
    fn desktop_exec(&self, id: &str) -> Option<Vec<String>> {
        let file = if id.ends_with(".desktop") {
            id.to_string()
        } else {
            format!("{id}.desktop")
        };
        self.data_dirs.iter().find_map(|d| {
            let text = fs::read_to_string(d.join("applications").join(&file)).ok()?;
            exec_args(&ini_value(&text, "Desktop Entry", "Exec")?)
        })
    }

    /// Whether the command's program exists, and for `env NAME=value prog`,
    /// whether `prog` does too.
    fn programs_exist(&self, args: &[String]) -> bool {
        let mut programs = vec![args[0].as_str()];
        if basename(&args[0]) == "env" {
            match args[1..]
                .iter()
                .find(|a| !a.starts_with('-') && !a.contains('='))
            {
                Some(program) => programs.push(program),
                None => return false,
            }
        }
        programs.iter().all(|p| self.executable(p))
    }

    fn executable(&self, program: &str) -> bool {
        let runs = |path: &Path| {
            fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        };
        if program.contains('/') {
            return runs(Path::new(program));
        }
        self.path.iter().any(|dir| runs(&dir.join(program)))
    }
}

/// Adds the terminal's own working-directory flag when it has one in
/// `WORKDIR_FLAGS`, after the user's arguments.
fn with_workdir(args: Vec<String>, dir: &Path) -> Vec<OsString> {
    let flag = args
        .iter()
        .filter(|a| !a.starts_with('-') && !a.contains('='))
        .find_map(|a| {
            let name = basename(a).to_ascii_lowercase();
            WORKDIR_FLAGS
                .iter()
                .find(|(t, _)| name.contains(t))
                .map(|(_, f)| *f)
        });
    let mut out: Vec<OsString> = args.into_iter().map(OsString::from).collect();
    if let Some(flag) = flag {
        let mut arg = OsString::from(flag);
        arg.push("=");
        arg.push(dir);
        out.push(arg);
    }
    out
}

fn basename(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

/// Splits a desktop entry Exec value into arguments, dropping field codes
/// such as `%f` and `%U` since Lark passes no files.
fn exec_args(exec: &str) -> Option<Vec<String>> {
    let args: Vec<String> = shlex::split(exec)?
        .into_iter()
        .filter(|a| !(a.len() == 2 && a.starts_with('%') && a != "%%"))
        .map(|a| a.replace("%%", "%"))
        .collect();
    (!args.is_empty()).then_some(args)
}

/// The value of `key` in `[group]` of an INI-style file such as a desktop
/// entry or `kdeglobals`, with KConfig's `\s`-style escapes undone. Accepts
/// KConfig's `key[$e]` form; ignores translated `key[de]` lines.
fn ini_value(text: &str, group: &str, key: &str) -> Option<String> {
    let mut in_group = false;
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_group = name == group;
            continue;
        }
        let Some((name, value)) = line.split_once('=').filter(|_| in_group) else {
            continue;
        };
        let name = name.trim_end();
        let bare = name.split_once("[$").map_or(name, |(bare, _)| bare);
        if bare == key {
            return Some(unescape(value.trim_start()));
        }
    }
    None
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn chooser_treats_nonzero_exit_as_failure() {
        assert!(!command_succeeded(&mut Command::new("/bin/false")));
        assert!(command_succeeded(&mut Command::new("/bin/true")));
    }

    #[test]
    fn terminal_command_preserves_the_application_arguments() {
        let fx = Fixture::new("there-with-command");
        fx.program("bin/konsole");
        let run = [OsString::from("vim"), OsString::from("/w/a file")];
        let terminal = fx
            .terminals(None)
            .launch_command(Path::new("/w"), Some(&run))
            .unwrap();
        assert_eq!(terminal.get_program(), "konsole");
        assert_eq!(
            terminal.get_args().collect::<Vec<_>>(),
            ["--workdir=/w", "-e", "vim", "/w/a file"]
        );
        assert_eq!(terminal.get_current_dir(), Some(Path::new("/w")));
    }

    /// A disposable XDG layout with a bin folder on its PATH.
    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("lark-terminal-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            for dir in ["config", "data/applications", "bin"] {
                fs::create_dir_all(root.join(dir)).unwrap();
            }
            Fixture { root }
        }

        fn program(&self, rel: &str) -> PathBuf {
            let path = self.root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "#!/bin/sh\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        fn write(&self, rel: &str, text: &str) {
            fs::write(self.root.join(rel), text).unwrap();
        }

        fn terminals(&self, terminal_var: Option<&str>) -> Terminals {
            Terminals {
                config_dirs: vec![self.root.join("config")],
                data_dirs: vec![self.root.join("data")],
                terminal_var: terminal_var.map(String::from),
                path: vec![self.root.join("bin")],
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn plasma_ghostty_appimage_keeps_env_and_gets_its_working_directory() {
        let args = exec_args(
            "env DESKTOPINTEGRATION=1 /opt/fake/AppImages/ghostty.appimage --gtk-single-instance=true",
        )
        .unwrap();
        let dir = Path::new("/srv/fake folder/a'b");
        assert_eq!(
            with_workdir(args, dir),
            [
                "env",
                "DESKTOPINTEGRATION=1",
                "/opt/fake/AppImages/ghostty.appimage",
                "--gtk-single-instance=true",
                "--working-directory=/srv/fake folder/a'b",
            ]
            .map(OsString::from)
        );
    }

    #[test]
    fn plasma_command_wins_when_its_service_entry_is_missing() {
        let fx = Fixture::new("plasma");
        fx.program("bin/env");
        fx.program("bin/konsole");
        let ghostty = fx.program("AppImages/ghostty.appimage");
        fx.write(
            "config/kdeglobals",
            &format!(
                "[KDE]\nTerminalApplication=wrong\n\n[General]\nTerminalApplication=env DESKTOPINTEGRATION=1 {}\\s--gtk-single-instance=true\nTerminalService=ghostty.desktop\n",
                ghostty.display()
            ),
        );
        let args = fx
            .terminals(Some("konsole"))
            .command(Path::new("/w"), None)
            .unwrap();
        assert_eq!(args[0], "env");
        assert_eq!(args[2], ghostty.as_os_str());
        assert_eq!(
            args[3..],
            ["--gtk-single-instance=true", "--working-directory=/w"].map(OsString::from)
        );
    }

    #[test]
    fn plasma_service_entry_comes_first_without_field_codes() {
        let fx = Fixture::new("service");
        fx.program("bin/ghostty");
        fx.program("bin/xterm");
        fx.write(
            "config/kdeglobals",
            "[General]\nTerminalApplication=xterm\nTerminalService=com.mitchellh.ghostty\n",
        );
        fx.write(
            "data/applications/com.mitchellh.ghostty.desktop",
            "[Desktop Entry]\nExec[de]=nope\nExec=ghostty --gtk-single-instance=true %U\n[Desktop Action new]\nExec=other\n",
        );
        let args = fx.terminals(None).command(Path::new("/w"), None).unwrap();
        assert_eq!(
            args,
            [
                "ghostty",
                "--gtk-single-instance=true",
                "--working-directory=/w"
            ]
            .map(OsString::from)
        );
    }

    #[test]
    fn missing_programs_fall_through_to_terminal_var_then_common_terminals() {
        let fx = Fixture::new("fallback");
        fx.program("bin/foot");
        fx.program("bin/xterm");
        fx.write(
            "config/kdeglobals",
            "[General]\nTerminalApplication=/gone/ghostty\n",
        );
        let dir = Path::new("/w");
        let args = fx
            .terminals(Some("foot --server-less"))
            .command(dir, None)
            .unwrap();
        assert_eq!(
            args,
            ["foot", "--server-less", "--working-directory=/w"].map(OsString::from)
        );
        let args = fx
            .terminals(Some("absent-term"))
            .command(dir, None)
            .unwrap();
        assert_eq!(args, ["foot", "--working-directory=/w"].map(OsString::from));
        fs::remove_file(fx.root.join("bin/foot")).unwrap();
        assert_eq!(
            fx.terminals(None).command(dir, None).unwrap(),
            [OsString::from("xterm")]
        );
    }
}
