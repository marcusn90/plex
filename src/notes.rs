//! `Notes` entity: the user's saved notes / prompt templates, global to the app (shared by
//! every Notes panel) and kept in `notes.json` next to the saved session. No rendering.

use std::io;
use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, Task};
use serde::{Deserialize, Serialize};

use crate::state;
use crate::workspaces::SAVE_DELAY;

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
    path: Option<PathBuf>,
    // A debounced save is scheduled.
    save_pending: bool,
    // What was last written (or read), so unchanged notes aren't written again.
    last_saved: Option<String>,
}

/// Emitted when writing `notes.json` failed; `main` shows it in the status bar.
pub struct SaveFailed(pub String);

impl EventEmitter<SaveFailed> for Notes {}

// The one `Notes` every panel shows.
struct GlobalNotes(Entity<Notes>);

impl Global for GlobalNotes {}

impl Notes {
    /// Notes `notes` (as loaded), saved to `path` shortly after each change and on quit.
    pub fn new(notes: Vec<Note>, path: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        cx.on_app_quit(|this, cx| {
            let save = this.save(cx);
            async move {
                if let Some(save) = save {
                    save.await;
                }
            }
        })
        .detach();
        let mut this = Self {
            notes: Vec::new(),
            next_id: 0,
            path,
            save_pending: false,
            last_saved: None,
        };
        for mut note in notes {
            note.id = this.take_id();
            this.notes.push(note);
        }
        this.last_saved = Some(this.to_json());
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
        if self.path.is_none() || self.save_pending {
            return;
        }
        self.save_pending = true;
        // Debounced like the session, so typing in a note writes the file once.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let save = this.update(cx, |this, cx| {
                this.save_pending = false;
                this.save(cx)
            });
            if let Ok(Some(save)) = save {
                save.await;
            }
        })
        .detach();
    }

    fn to_json(&self) -> String {
        let file = NotesFile {
            version: VERSION,
            notes: self.notes.clone(),
        };
        serde_json::to_string_pretty(&file).unwrap_or_default()
    }

    // Writes the notes in the background if they changed since the last write. A failure is
    // emitted and the notes are written again on the next change.
    fn save(&mut self, cx: &mut Context<Self>) -> Option<Task<()>> {
        let path = self.path.clone()?;
        let json = self.to_json();
        if self.last_saved.as_ref() == Some(&json) {
            return None;
        }
        self.last_saved = Some(json.clone());
        let write = cx.background_spawn(async move { state::save(&path, &json) });
        Some(cx.spawn(async move |this, cx| {
            if let Err(err) = write.await {
                let _ = this.update(cx, |this, cx| {
                    this.last_saved = None;
                    cx.emit(SaveFailed(format!("Couldn't save notes: {err}")));
                });
            }
        }))
    }
}

/// `notes.json`, next to the saved session; `None` without a home folder.
pub fn default_path() -> Option<PathBuf> {
    Some(state::default_path()?.with_file_name("notes.json"))
}

/// Reads the saved notes, with a note on what went wrong; none when nothing was saved yet.
/// An unreadable or newer file is moved aside, since the next save overwrites it.
pub fn load(path: &Path) -> (Vec<Note>, Vec<String>) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return (Vec::new(), Vec::new()),
        Err(err) => return (Vec::new(), vec![format!("Couldn't read notes: {err}")]),
    };
    match serde_json::from_str::<NotesFile>(&text) {
        Ok(file) if file.version <= VERSION => (file.notes, Vec::new()),
        Ok(file) => {
            let newer = state::move_aside(path, "newer");
            let note = format!(
                "Notes were saved by a newer Plex (format {}); not loaded, the file was moved \
                 to {}",
                file.version,
                newer.display()
            );
            (Vec::new(), vec![note])
        }
        Err(err) => {
            let broken = state::move_aside(path, "broken");
            let note = format!(
                "Couldn't read notes ({err}); the file was moved to {}",
                broken.display()
            );
            (Vec::new(), vec![note])
        }
    }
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
        std::fs::write(&path, format!(r#"{{"version": {}}}"#, VERSION + 1)).unwrap();
        let (notes, problems) = load(&path);
        assert!(notes.is_empty());
        assert!(problems[0].contains("newer"), "{problems:?}");
        assert!(dir.join("notes.json.newer").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
