//! Marks a folder Plex owns as trusted in Claude Code's config, so Claude started there doesn't
//! first ask "Do you trust this folder?" nor whether to allow external `CLAUDE.md` imports.
//! `plex --trust-folder <dir>` runs it in the agent's shell right before `claude`. No gpui.

use std::path::{Path, PathBuf};

/// First argument that runs the binary to trust a folder (see `run`).
pub const TRUST_ARG: &str = "--trust-folder";

/// Claude Code's config file: `$CLAUDE_CONFIG_DIR/.claude.json` when that's set, else
/// `~/.claude.json`.
fn config_file() -> Option<PathBuf> {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir).join(".claude.json")),
        None => Some(crate::paths::home_dir()?.join(".claude.json")),
    }
}

// The project keys set to `true`: the folder trusted, and its external `CLAUDE.md` imports
// allowed (and that warning seen). Plex's folders load the repos' `CLAUDE.md` files with
// `--add-dir`, so a repo's own `@AGENTS.md` is "external" there; without this Claude asks at
// every task's lead start, before any hook can tell Plex.
const KEYS: [&str; 3] = [
    "hasTrustDialogAccepted",
    "hasClaudeMdExternalIncludesApproved",
    "hasClaudeMdExternalIncludesWarningShown",
];

/// `config` (Claude Code's config JSON) with `dir` trusted: `projects["<dir>"]`'s `KEYS` set,
/// nothing else changed. `Ok(None)` when they're all set already.
/// Errors for text that isn't a JSON object, which is left alone. Keys keep their order
/// (serde_json's `preserve_order`, turned on by a dependency; sorted without it, which Claude
/// Code wouldn't mind either).
pub fn trusted(config: &str, dir: &Path) -> Result<Option<String>, String> {
    let mut json: serde_json::Value =
        serde_json::from_str(config).map_err(|err| format!("not JSON: {err}"))?;
    let key = dir.to_str().ok_or("the folder isn't UTF-8")?;
    let root = json.as_object_mut().ok_or("not a JSON object")?;
    let projects = root
        .entry("projects")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or("its projects aren't an object")?;
    let project = projects
        .entry(key)
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or("the folder's entry isn't an object")?;
    let set = |project: &serde_json::Map<_, _>, key| {
        project.get(key) == Some(&serde_json::Value::Bool(true))
    };
    if KEYS.iter().all(|key| set(project, *key)) {
        return Ok(None);
    }
    for key in KEYS {
        project.insert(key.into(), true.into());
    }
    // Two-space indent, as Claude Code writes it.
    serde_json::to_string_pretty(&json)
        .map(Some)
        .map_err(|err| err.to_string())
}

/// Trusts `dir` in Claude Code's config `file`: written whole to a temp file next to it, then
/// renamed over it. A missing or unreadable file isn't made or overwritten: Claude then asks
/// as usual.
pub fn trust(file: &Path, dir: &Path) -> Result<(), String> {
    let config = std::fs::read_to_string(file)
        .map_err(|err| format!("can't read {}: {err}", file.display()))?;
    let Some(updated) =
        trusted(&config, dir).map_err(|err| format!("{}: {err}", file.display()))?
    else {
        return Ok(());
    };
    let tmp = file.with_extension(format!("json.plex-{}", std::process::id()));
    let written = std::fs::write(&tmp, updated).and_then(|_| {
        // Keeps the file private (it holds account details), as Claude Code makes it.
        let permissions = std::fs::metadata(file)?.permissions();
        std::fs::set_permissions(&tmp, permissions)?;
        std::fs::rename(&tmp, file)
    });
    if let Err(err) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("can't write {}: {err}", file.display()));
    }
    Ok(())
}

/// `plex --trust-folder <dir>`: trusts `<dir>` (absolute) in Claude Code's config, found the way
/// Claude Code finds it in this environment (the agent's shell). Problems only go to stderr;
/// Claude starts next either way.
pub fn run() {
    let dir = std::env::args_os().nth(2).map(PathBuf::from);
    let result = match (dir, config_file()) {
        (Some(dir), Some(file)) if dir.is_absolute() => trust(&file, &dir),
        (Some(_), Some(_)) => Err("the folder must be absolute".to_string()),
        (None, _) => Err("no folder given".to_string()),
        (_, None) => Err("no home folder".to_string()),
    };
    if let Err(err) = result {
        eprintln!("plex: couldn't trust the folder for Claude Code ({err}); it will ask.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = "/Users/me/.plex/workspaces/abc";

    fn project(json: &str) -> serde_json::Value {
        let json: serde_json::Value = serde_json::from_str(json).unwrap();
        json["projects"][DIR].clone()
    }

    #[test]
    fn sets_only_the_trust_key() {
        let config = r#"{
            "numStartups": 3,
            "oauthAccount": {"email": "x"},
            "projects": {
                "/Users/me/code": {"hasTrustDialogAccepted": false, "allowedTools": []},
                "/Users/me/.plex/workspaces/abc": {"lastCost": 1.5}
            }
        }"#;
        let updated = trusted(config, Path::new(DIR)).unwrap().unwrap();
        let mut expected: serde_json::Value = serde_json::from_str(config).unwrap();
        for key in KEYS {
            expected["projects"][DIR][key] = true.into();
        }
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&updated).unwrap(),
            expected
        );
        assert_eq!(project(&updated)["lastCost"], 1.5);
    }

    #[test]
    fn adds_the_folder_and_projects_when_missing() {
        let updated = trusted(r#"{"numStartups": 1}"#, Path::new(DIR))
            .unwrap()
            .unwrap();
        assert_eq!(project(&updated)["hasTrustDialogAccepted"], true);
        let json: serde_json::Value = serde_json::from_str(&updated).unwrap();
        assert_eq!(json["numStartups"], 1);
    }

    #[test]
    fn trusted_already_needs_no_write() {
        let config = format!(
            r#"{{"projects": {{"{DIR}": {{"hasTrustDialogAccepted": true,
                "hasClaudeMdExternalIncludesApproved": true,
                "hasClaudeMdExternalIncludesWarningShown": true}}}}}}"#
        );
        assert_eq!(trusted(&config, Path::new(DIR)), Ok(None));
    }

    #[test]
    fn a_trusted_folder_gets_its_imports_allowed() {
        // Trusted before Plex allowed imports too, or the user said no to them once.
        let config = format!(
            r#"{{"projects": {{"{DIR}": {{"hasTrustDialogAccepted": true,
                "hasClaudeMdExternalIncludesApproved": false}}}}}}"#
        );
        let updated = trusted(&config, Path::new(DIR)).unwrap().unwrap();
        for key in KEYS {
            assert_eq!(project(&updated)[key], true, "{key}");
        }
    }

    #[test]
    fn odd_configs_are_left_alone() {
        for config in ["", "not json", "[]", r#"{"projects": 3}"#] {
            assert!(trusted(config, Path::new(DIR)).is_err(), "{config}");
        }
        let entry = format!(r#"{{"projects": {{"{DIR}": "x"}}}}"#);
        assert!(trusted(&entry, Path::new(DIR)).is_err());
    }

    #[test]
    fn trust_rewrites_the_file_and_never_creates_one() {
        let dir = std::env::temp_dir().join(format!("plex-trust-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(".claude.json");

        assert!(trust(&file, Path::new(DIR)).is_err());
        assert!(!file.exists());

        std::fs::write(&file, "{oops").unwrap();
        assert!(trust(&file, Path::new(DIR)).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{oops");

        std::fs::write(&file, r#"{"userID": "u"}"#).unwrap();
        trust(&file, Path::new(DIR)).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(project(&text)["hasTrustDialogAccepted"], true);
        // Nothing left next to it.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
