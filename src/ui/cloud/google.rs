//! Optional Drive places. Connection strings apply the same flags to the
//! mount, metadata, sharing and offline copies without changing the account.
use super::rclone::Rclone;
use super::{mounts, service, Account};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(in crate::ui) enum Group {
    Shared,
    Starred,
    Drives,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Self::Shared => "Shared with me",
            Self::Starred => "Starred",
            Self::Drives => "Shared drives",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct View {
    pub parent: String,
    pub label: String,
    pub group: Group,
    team: Option<String>,
}

impl View {
    pub fn remote(&self) -> String {
        let options = match &self.team {
            Some(id) => format!("team_drive={id},root_folder_id="),
            None if self.group == Group::Shared => "shared_with_me=true".into(),
            None => "starred_only=true".into(),
        };
        format!("{},{options}:", self.parent)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Preferences(Vec<(String, Group)>);

fn file() -> Result<PathBuf, String> {
    crate::browse::settings::config_file()
        .map(|p| p.with_file_name("google-places.json"))
        .ok_or("No settings folder.".into())
}

fn read(path: &Path) -> Result<Preferences, String> {
    match std::fs::read(path) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Preferences::default()),
        Err(e) => Err(e.to_string()),
    }
}

pub(super) fn groups() -> Vec<(String, Group)> {
    file().and_then(|path| read(&path)).unwrap_or_default().0
}

pub(super) fn toggle(name: String, group: Group) -> Result<(), String> {
    let path = file()?;
    let mut prefs = read(&path)?;
    let choice = (name, group);
    if let Some(ix) = prefs.0.iter().position(|v| *v == choice) {
        prefs.0.remove(ix);
    } else {
        prefs.0.push(choice);
    }
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    serde_json::to_writer(&tmp, &prefs).map_err(|e| e.to_string())?;
    tmp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn views(rc: &Rclone, parent: &str, group: Group) -> Result<Vec<View>, String> {
    let simple = View {
        parent: parent.into(),
        label: group.label().into(),
        group,
        team: None,
    };
    if group != Group::Drives {
        return Ok(vec![simple]);
    }
    let list = service::json(
        rc.command()
            .args(["backend", "drives", &format!("{parent}:")]),
        "list shared drives",
    )?;
    let drives = list.as_array().ok_or("Unreadable shared drive list.")?;
    Ok(drives
        .iter()
        .filter_map(|v| {
            let id = v["id"].as_str()?;
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return None;
            }
            Some(View {
                label: v["name"].as_str()?.into(),
                team: Some(id.into()),
                ..simple.clone()
            })
        })
        .collect())
}

pub(super) fn account(view: View, table: &[(String, PathBuf)]) -> Account {
    let key = view.team.as_deref().unwrap_or(&view.label);
    let name = format!("{} · {key}", view.parent);
    let dir = mounts::base().join(&name);
    let mount = table
        .iter()
        .any(|(n, p)| *n == name && *p == dir)
        .then_some(dir);
    Account {
        name,
        kind: "drive".into(),
        owned: mount.is_some(),
        mount,
        view: Some(view),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_chosen_account_uses_the_filter() {
        let rc = Rclone {
            bin: "unused".into(),
            config: None,
        };
        for (group, flag) in [
            (Group::Shared, "shared_with_me"),
            (Group::Starred, "starred_only"),
        ] {
            let view = views(&rc, "Company", group).unwrap().pop().unwrap();
            assert_eq!(view.remote(), format!("Company,{flag}=true:"));
        }
        let team = View {
            parent: "Team".into(),
            label: "a/b".into(),
            team: Some("123".into()),
            group: Group::Drives,
        };
        assert_eq!(team.remote(), "Team,team_drive=123,root_folder_id=:");
        assert_eq!(account(team, &[]).name, "Team · 123");
    }
}
