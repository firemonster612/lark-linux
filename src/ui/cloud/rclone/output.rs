//! Reading what rclone prints: accounts, setup questions, sign-in links and
//! errors, worded for people and stripped of anything secret.

use super::{Question, Step};

/// The JSON body of an rc reply, or a friendly error. A failed call echoes
/// the request, password included, under `input`, so only `error` is read.
pub(super) fn rc_reply(reply: &str) -> Result<String, String> {
    let (head, body) = reply
        .split_once("\r\n\r\n")
        .ok_or("rclone gave no setup answer.")?;
    if head.split_whitespace().nth(1) == Some("200") {
        return Ok(body.to_string());
    }
    let error = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["error"].as_str().map(String::from))
        .unwrap_or_default();
    Err(friendly(&[error]))
}

pub fn spawn_error(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        NOT_INSTALLED.into()
    } else {
        format!("Could not start rclone: {e}")
    }
}

pub const NOT_INSTALLED: &str =
    "rclone is not installed. Install it from your package manager or rclone.org, then refresh.";

/// `listremotes --long` lines look like `name:   type`.
pub(super) fn parse_remotes(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|line| {
            let (name, kind) = line.split_once(':')?;
            let name = name.trim();
            (!name.is_empty()).then(|| (name.to_string(), kind.trim().to_string()))
        })
        .collect()
}

/// The JSON `config create --non-interactive` prints: the next question, or
/// an empty state once setup is complete.
pub(super) fn parse_step(out: &str) -> Result<Step, String> {
    let start = out.find('{').ok_or("rclone gave no setup answer.")?;
    let json: serde_json::Value = serde_json::from_str(&out[start..])
        .map_err(|_| "rclone gave an unreadable setup answer.")?;
    let state = json["State"].as_str().unwrap_or_default();
    let error = json["Error"].as_str().filter(|e| !e.is_empty());
    let option = &json["Option"];
    if state.is_empty() || option.is_null() {
        return match error {
            Some(e) => Err(friendly(&[e.to_string()])),
            None => Ok(Step::Done),
        };
    }
    let text = |v: &serde_json::Value| match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    };
    let choices = option["Examples"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| (text(&e["Value"]), text(&e["Help"])))
        .collect();
    let default = match text(&option["DefaultStr"]) {
        s if s.is_empty() => text(&option["Default"]),
        s => s,
    };
    Ok(Step::Ask(Question {
        state: state.to_string(),
        help: text(&option["Help"]).trim().to_string(),
        default,
        choices,
        exclusive: option["Exclusive"].as_bool().unwrap_or(false),
        password: option["IsPassword"].as_bool().unwrap_or(false),
        error: error.map(|e| redact(e.trim())),
    }))
}

/// The address in rclone's "go to the following link" line.
pub(super) fn sign_in_link(line: &str) -> Option<String> {
    let at = line.find("http://127.0.0.1:")?;
    let link = line[at..].split_whitespace().next()?;
    Some(link.to_string())
}

/// A short message for rclone's error lines, never echoing a secret.
pub fn friendly(stderr: &[String]) -> String {
    let all = stderr.join("\n").to_lowercase();
    let known = [
        (
            &[
                "fusermount",
                "fuse device",
                "fuse: device not found",
                "failed to mount fuse",
            ][..],
            "Connecting needs FUSE. Install fuse3 (or macFUSE on macOS), then try again.",
        ),
        (
            &[
                "already mounted",
                "mountpoint is not empty",
                "directory not empty",
            ][..],
            "The folder for this account is already in use.",
        ),
        (
            &["didn't find section", "couldn't find section"][..],
            "This account is no longer in rclone's settings. Refresh the list.",
        ),
        (
            &[
                "invalid_grant",
                "token expired",
                "cannot fetch token",
                "couldn't fetch token",
            ][..],
            "The sign-in has expired. Remove the account and add it again.",
        ),
        (
            &["401", "unauthorized", "authentication failed"][..],
            "The server rejected the user name or password.",
        ),
        (
            &[
                "no such host",
                "network is unreachable",
                "connection refused",
                "dial tcp",
                "i/o timeout",
            ][..],
            "Can't reach the server. Check the address and your connection.",
        ),
        (
            &["address already in use", "53682"][..],
            "Another sign-in is still waiting in the browser. Finish or close it, then try again.",
        ),
    ];
    if let Some((_, msg)) = known
        .iter()
        .find(|(needles, _)| needles.iter().any(|n| all.contains(n)))
    {
        return msg.to_string();
    }
    stderr
        .iter()
        .rev()
        .map(|l| strip_log_prefix(l))
        .find(|l| !l.is_empty())
        .map_or_else(|| "rclone failed without saying why.".into(), redact)
}

/// Drops rclone's `2026/12/15 10:00:00 ERROR : ` prefix.
fn strip_log_prefix(line: &str) -> &str {
    let line = line.trim();
    for level in ["CRITICAL :", "ERROR :", "NOTICE:", "NOTICE :", "Failed to"] {
        if let Some(at) = line.find(level) {
            let rest = &line[at..];
            return rest
                .strip_prefix(level)
                .unwrap_or(rest)
                .trim_start_matches(':')
                .trim();
        }
    }
    line
}

/// The message, unless it mentions something secret; long ones are cut.
fn redact(line: &str) -> String {
    let lower = line.to_lowercase();
    if ["token", "password", "secret", "pass="]
        .iter()
        .any(|w| lower.contains(w))
    {
        return "rclone reported a sign-in error. Run rclone in a terminal for details.".into();
    }
    let mut short: String = line.chars().take(200).collect();
    if short.len() < line.len() {
        short.push('…');
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_remotes() {
        let out = "gdrive:     drive\nMy Files:   onedrive\n\n";
        assert_eq!(
            parse_remotes(out),
            vec![
                ("gdrive".into(), "drive".into()),
                ("My Files".into(), "onedrive".into())
            ]
        );
    }

    #[test]
    fn parses_setup_steps() {
        let done = r#"{"State":"","Option":null,"Error":"","Result":""}"#;
        assert_eq!(parse_step(done), Ok(Step::Done));
        let ask = r#"{
            "State": "choose_type,,",
            "Option": {"Name":"config_type","Help":"Type of connection\n","Default":"onedrive",
              "Examples":[{"Value":"onedrive","Help":"OneDrive Personal or Business"},
                          {"Value":"sharepoint","Help":"Root Sharepoint site"}],
              "Exclusive":true,"IsPassword":false},
            "Error": ""
        }"#;
        let Ok(Step::Ask(q)) = parse_step(ask) else {
            panic!("expected a question")
        };
        assert_eq!(q.state, "choose_type,,");
        assert_eq!(q.help, "Type of connection");
        assert_eq!(q.default, "onedrive");
        assert_eq!(q.choices.len(), 2);
        assert!(q.exclusive && q.error.is_none());
        let bool_default =
            r#"{"State":"s","Option":{"Help":"Shared drive?","Default":false},"Error":""}"#;
        let Ok(Step::Ask(q)) = parse_step(bool_default) else {
            panic!()
        };
        assert_eq!(q.default, "false");
    }

    #[test]
    fn errors_stay_friendly_and_secret_free() {
        let lines = |s: &str| s.lines().map(String::from).collect::<Vec<_>>();
        assert!(friendly(&lines("2026/12/15 ERROR : fusermount: exec not found")).contains("FUSE"));
        assert_eq!(
            friendly(&lines("2026/12/15 10:00:00 ERROR : something odd happened")),
            "something odd happened"
        );
        let leaked = friendly(&lines(
            r#"Failed to create: bad token {"access_token":"abc"}"#,
        ));
        assert!(!leaked.contains("abc"));
        assert_eq!(friendly(&[]), "rclone failed without saying why.");
    }

    #[test]
    fn rc_errors_never_echo_the_request() {
        let failed = "HTTP/1.0 500 Internal Server Error\r\nContent-Type: application/json\r\n\r\n\
            {\"error\":\"couldn't find backend for type \\\"x\\\"\",\
            \"input\":{\"parameters\":{\"pass\":\"hunter2\"}},\"status\":500}";
        let err = rc_reply(failed).unwrap_err();
        assert!(
            err.contains("couldn't find backend") && !err.contains("hunter2"),
            "{err}"
        );
        let ok = "HTTP/1.0 200 OK\r\n\r\n{\"State\":\"\"}";
        assert_eq!(rc_reply(ok), Ok("{\"State\":\"\"}".into()));
    }

    #[test]
    fn finds_the_sign_in_link() {
        let line = "NOTICE: go to the following link: http://127.0.0.1:53682/auth?state=xyz";
        assert_eq!(
            sign_in_link(line).as_deref(),
            Some("http://127.0.0.1:53682/auth?state=xyz")
        );
        assert_eq!(sign_in_link("NOTICE: Got code"), None);
    }
}
