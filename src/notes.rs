//! `Notes` entity: the user's saved notes / prompt templates, global to the app (shared by
//! every Notes panel) and kept in `notes.json` next to the saved session. No rendering.

use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Context, Entity, EventEmitter, Global};
use serde::{Deserialize, Serialize};

use crate::state::{self, JsonFile, SaveFailed, Saved};

/// Format of `notes.json`; bump it on a change older versions can't read.
pub const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    // Only identifies the note while the app runs (editing, buttons); given on load.
    #[serde(skip)]
    pub id: usize,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
}

#[derive(Serialize, Deserialize)]
struct NotesFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    notes: Vec<Note>,
}

pub struct Notes {
    notes: Vec<Note>,
    next_id: usize,
    // `None` (tests, no home folder) saves nothing.
    file: Option<JsonFile>,
}

impl EventEmitter<SaveFailed> for Notes {}

// The one `Notes` every panel shows.
struct GlobalNotes(Entity<Notes>);

impl Global for GlobalNotes {}

impl Notes {
    /// Notes `notes` (as loaded), saved to `path` shortly after each change and on quit.
    pub fn new(notes: Vec<Note>, path: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        Self::save_on_quit(cx);
        let mut this = Self {
            notes: Vec::new(),
            next_id: 0,
            file: None,
        };
        for mut note in notes {
            note.id = this.take_id();
            this.notes.push(note);
        }
        let loaded = this.to_json(cx).ok();
        this.file = path.map(|path| JsonFile::new(path, loaded));
        this
    }

    /// Makes `notes` the app's notes, shown by every Notes panel.
    pub fn set_global(notes: Entity<Notes>, cx: &mut App) {
        cx.set_global(GlobalNotes(notes));
    }

    /// The app's notes; empty and unsaved if `set_global` wasn't called (tests).
    pub fn global(cx: &mut App) -> Entity<Notes> {
        if let Some(notes) = cx.try_global::<GlobalNotes>() {
            return notes.0.clone();
        }
        let notes = cx.new(|cx| Notes::new(Vec::new(), None, cx));
        Self::set_global(notes.clone(), cx);
        notes
    }

    pub fn notes(&self) -> &[Note] {
        &self.notes
    }

    pub fn note(&self, id: usize) -> Option<&Note> {
        self.notes.iter().find(|note| note.id == id)
    }

    /// Adds an empty note at the top and returns its id.
    pub fn add(&mut self, cx: &mut Context<Self>) -> usize {
        let id = self.take_id();
        self.notes.insert(
            0,
            Note {
                id,
                title: String::new(),
                body: String::new(),
            },
        );
        self.changed(cx);
        id
    }

    pub fn set_title(&mut self, id: usize, title: String, cx: &mut Context<Self>) {
        if let Some(note) = self.notes.iter_mut().find(|note| note.id == id) {
            note.title = title;
            self.changed(cx);
        }
    }

    pub fn set_body(&mut self, id: usize, body: String, cx: &mut Context<Self>) {
        if let Some(note) = self.notes.iter_mut().find(|note| note.id == id) {
            note.body = body;
            self.changed(cx);
        }
    }

    pub fn remove(&mut self, id: usize, cx: &mut Context<Self>) {
        self.notes.retain(|note| note.id != id);
        self.changed(cx);
    }

    fn take_id(&mut self) -> usize {
        self.next_id += 1;
        self.next_id
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        // Debounced, so typing in a note writes the file once.
        self.schedule_save(cx);
    }
}

impl Saved for Notes {
    fn file(&mut self) -> Option<&mut JsonFile> {
        self.file.as_mut()
    }

    fn to_json(&self, _: &App) -> serde_json::Result<String> {
        let file = NotesFile {
            version: VERSION,
            notes: self.notes.clone(),
        };
        serde_json::to_string_pretty(&file)
    }

    fn save_failed(&mut self, err: String, cx: &mut Context<Self>) {
        cx.emit(SaveFailed(format!("Couldn't save notes: {err}")));
    }
}

/// `notes.json` in the app's data folder; `None` without a home folder.
pub fn default_path() -> Option<PathBuf> {
    Some(crate::paths::app_data_dir()?.join("notes.json"))
}

/// Reads the saved notes, with a note on what went wrong; none when nothing was saved yet.
/// An unreadable or newer file is moved aside, since the next save overwrites it.
pub fn load(path: &Path) -> (Vec<Note>, Vec<String>) {
    let (file, notes) = state::read_versioned::<NotesFile>(path, VERSION, "notes");
    (file.map(|file| file.notes).unwrap_or_default(), notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("plex-notes-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_file_is_no_notes() {
        let dir = temp_dir("missing");
        assert_eq!(load(&dir.join("notes.json")), (Vec::new(), Vec::new()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_notes_and_moves_broken_files_aside() {
        let dir = temp_dir("broken");
        let path = dir.join("notes.json");
        std::fs::write(
            &path,
            r#"{"version": 1, "notes": [{"title": "t", "body": "b"}]}"#,
        )
        .unwrap();
        let (notes, problems) = load(&path);
        assert!(problems.is_empty());
        assert_eq!(
            (notes[0].title.as_str(), notes[0].body.as_str()),
            ("t", "b")
        );

        std::fs::write(&path, "{ not json").unwrap();
        let (notes, problems) = load(&path);
        assert!(notes.is_empty());
        assert_eq!(problems.len(), 1);
        assert!(dir.join("notes.json.broken").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn newer_file_is_moved_aside() {
        let dir = temp_dir("newer");
        let path = dir.join("notes.json");
        // In a shape this version can't parse, which still counts as newer, not broken.
        let newer = format!(r#"{{"version": {}, "notes": "new shape"}}"#, VERSION + 1);
        std::fs::write(&path, newer).unwrap();
        let (notes, problems) = load(&path);
        assert!(notes.is_empty());
        assert!(problems[0].contains("newer"), "{problems:?}");
        assert!(dir.join("notes.json.newer").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
