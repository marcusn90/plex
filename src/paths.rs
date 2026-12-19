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

/// Where tests' external programs "are" (`IN_TESTS`): a path that doesn't exist, so running
/// it fails at once, with the program's own file name.
pub fn missing_program(name: &Path) -> PathBuf {
    Path::new("/plex-tests-run-no-real").join(name)
}

/// `program` in the first directory of `path_var` (a PATH value) that has it.
pub fn find_on_path(program: &str, path_var: &std::ffi::OsStr) -> Option<PathBuf> {
    std::env::split_paths(path_var)
        .map(|dir| dir.join(program))
        .find(|path| path.is_file())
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
    fn finds_program_on_path() {
        let dir = std::env::temp_dir().join(format!("plex-path-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/zed"), "").unwrap();
        let path_var = std::env::join_paths([dir.join("empty"), dir.join("bin")]).unwrap();
        assert_eq!(find_on_path("zed", &path_var), Some(dir.join("bin/zed")));
        assert_eq!(find_on_path("code", &path_var), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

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
}
