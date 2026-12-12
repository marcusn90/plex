//! Where things are on disk (home folder, the app's data folder, the working directory) and
//! paths named, shortened or quoted for display and shell input. No gpui.

use std::path::{Path, PathBuf};

/// The user's home folder (`$HOME`); `None` without one.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `~/.plex`, where the session, settings, notes and agent status files are kept; `None` without
/// a home folder.
pub fn app_data_dir() -> Option<PathBuf> {
    Some(home_dir()?.join(".plex"))
}

/// Moves the data folder of Plex versions before `~/.plex` there, if there's nothing at
/// `~/.plex` yet. Returns a note on what was done or went wrong.
pub fn move_old_app_data() -> Option<String> {
    let home = home_dir()?;
    move_app_data(
        &home.join("Library/Application Support/plex"),
        &home.join(".plex"),
    )
}

fn move_app_data(old: &Path, new: &Path) -> Option<String> {
    // `symlink_metadata`, so a dangling link at `new` also counts as taken.
    if !old.is_dir() || new.symlink_metadata().is_ok() {
        return None;
    }
    Some(match std::fs::rename(old, new) {
        Ok(()) => format!(
            "Moved Plex's data from {} to {}",
            old.display(),
            new.display()
        ),
        Err(err) => format!(
            "Couldn't move Plex's data from {} to {} ({err}); starting without it",
            old.display(),
            new.display()
        ),
    })
}

/// The app's working directory; "/" if it can't be read.
pub fn working_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

/// What a command-line argument names.
#[derive(Debug, PartialEq)]
pub enum PathArg {
    /// A folder to open as a workspace.
    Folder(PathBuf),
    /// A file: a workspace config.
    File(PathBuf),
}

/// The folder or file named by a command-line argument (relative to the working directory),
/// canonical so it compares equal to restored workspace roots.
pub fn path_arg(arg: &str) -> Result<PathArg, String> {
    match Path::new(arg).canonicalize() {
        Ok(path) if path.is_dir() => Ok(PathArg::Folder(path)),
        Ok(path) if path.is_file() => Ok(PathArg::File(path)),
        Ok(_) => Err(format!("{arg} is not a folder or file; not opened")),
        Err(err) => Err(format!("Can't open {arg}: {err}")),
    }
}

/// Last component of `path`, or the whole path for "/".
pub fn folder_name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}

/// `path` with the home folder as "~", to keep subtitles short.
pub fn home_relative(path: &Path) -> String {
    match home_dir()
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
    {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// `word` as one shell word: backslash before every ASCII char outside a safe set (spaces,
/// quotes, `$`, ...). `None` with control chars, which can't be pasted safely as one word.
pub fn shell_word(word: &str) -> Option<String> {
    if word.chars().any(char::is_control) {
        return None;
    }
    let mut escaped = String::with_capacity(word.len());
    for c in word.chars() {
        if c.is_ascii() && !c.is_ascii_alphanumeric() && !"/._-+,:@%".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    Some(escaped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_relative_shortens_only_inside_home() {
        let home = home_dir().unwrap();
        assert_eq!(
            home_relative(&home.join("projects/plex")),
            "~/projects/plex"
        );
        assert_eq!(home_relative(Path::new("/tmp/x")), "/tmp/x");
    }

    #[test]
    fn folder_name_of_root_is_the_path() {
        assert_eq!(folder_name(Path::new("/a/b")), "b");
        assert_eq!(folder_name(Path::new("/")), "/");
    }

    #[test]
    fn app_data_dir_is_in_home() {
        assert_eq!(app_data_dir(), Some(home_dir().unwrap().join(".plex")));
    }

    #[test]
    fn old_app_data_is_moved_once() {
        let dir = std::env::temp_dir().join(format!("plex-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (old, new) = (dir.join("old"), dir.join("new"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("state.json"), "{}").unwrap();

        assert!(move_app_data(&old, &new).unwrap().starts_with("Moved"));
        assert!(!old.exists());
        assert_eq!(
            std::fs::read_to_string(new.join("state.json")).unwrap(),
            "{}"
        );

        // Nothing left to move; and an existing new folder is never replaced.
        assert_eq!(move_app_data(&old, &new), None);
        std::fs::create_dir_all(&old).unwrap();
        assert_eq!(move_app_data(&old, &new), None);
        assert!(old.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
