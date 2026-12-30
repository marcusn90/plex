use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::time::Duration;

use alacritty_terminal::event::{Event, EventListener, Notify, OnResize, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, Msg, Notifier};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term, TermMode, viewport_to_point};
use alacritty_terminal::tty::{self, Shell};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{App, AppContext, Context, Entity};

// Shortest time between two redraws of a terminal while it's printing.
const REDRAW_INTERVAL: Duration = Duration::from_millis(16);
// How often and how many times a closed terminal's shell is hung up until it has quit.
const HANG_UP_INTERVAL: Duration = Duration::from_millis(50);
const HANG_UP_TRIES: u32 = 100;

// Shells that may still be running (spawned pid + a PTY handle), hung up when the process exits:
// the hangup threads of dropped terminals die with it, and terminals still open get none.
static RUNNING: Mutex<Vec<(u32, std::fs::File)>> = Mutex::new(Vec::new());

/// Forwards terminal events from the PTY thread to the UI thread.
#[derive(Clone)]
pub struct Listener(UnboundedSender<Event>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        // Receiver is gone only when the Terminal entity was dropped; nothing to do then.
        let _ = self.0.unbounded_send(event);
    }
}

/// A shell running in a PTY plus the emulated terminal state.
pub struct Terminal {
    pub term: Arc<FairMutex<Term<Listener>>>,
    notifier: Notifier,
    // The spawned process and our own handle on the PTY, to find the foreground process and
    // its current directory. A dup, so the fd can't be closed (and reused) under us.
    pid: u32,
    pty: std::fs::File,
    size: WindowSize,
    pub exited: bool,
}

impl Terminal {
    /// Spawns `shell` (or the user's login shell when `None`) in `working_directory`.
    pub fn spawn(
        shell: Option<Shell>,
        working_directory: PathBuf,
        cx: &mut App,
    ) -> std::io::Result<Entity<Self>> {
        // Starting size only; the view resizes to the real bounds on first paint.
        let size = WindowSize {
            num_lines: 24,
            num_cols: 80,
            cell_width: 8,
            cell_height: 16,
        };
        let (events_tx, mut events_rx) = unbounded();
        let listener = Listener(events_tx);

        let term = Term::new(
            Config::default(),
            &TermSize::new(size.num_cols as usize, size.num_lines as usize),
            listener.clone(),
        );
        let term = Arc::new(FairMutex::new(term));

        // Passed to the child only, never set on our own process environment.
        let env = HashMap::from([
            ("TERM".to_string(), "xterm-256color".to_string()),
            ("COLORTERM".to_string(), "truecolor".to_string()),
        ]);
        let options = tty::Options {
            shell,
            working_directory: Some(working_directory),
            drain_on_exit: true,
            env,
        };
        let pty = tty::new(&options, size, 0)?;
        let pid = pty.child().id();
        let pty_file = pty.file().try_clone()?;
        track(pid, pty.file().try_clone()?);
        let event_loop = EventLoop::new(term.clone(), listener, pty, options.drain_on_exit, false)?;
        let notifier = Notifier(event_loop.channel());
        event_loop.spawn();

        Ok(cx.new(|cx: &mut Context<Self>| {
            cx.spawn(async move |this, cx| {
                while let Some(event) = events_rx.next().await {
                    // Everything queued meanwhile is handled together, so a burst of output
                    // redraws once.
                    let mut events = vec![event];
                    while let Ok(event) = events_rx.try_recv() {
                        events.push(event);
                    }
                    let result = this.update(cx, |this, cx| {
                        for event in events {
                            this.handle_event(event, cx);
                        }
                    });
                    if result.is_err() {
                        break;
                    }
                    // While output keeps coming, redraw at most ~60 times a second: each redraw
                    // reshapes the changed rows, and at the display's rate (120Hz) a few busy
                    // terminals saturate the UI thread. Output after a pause shows at once.
                    // smol's timer runs on real time, unlike gpui's, which tests drive by hand.
                    smol::Timer::after(REDRAW_INTERVAL).await;
                }
            })
            .detach();

            Self {
                term,
                notifier,
                pid,
                pty: pty_file,
                size,
                exited: false,
            }
        }))
    }

    fn handle_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Wakeup => cx.notify(),
            // Replies to terminal queries (e.g. cursor position reports).
            Event::PtyWrite(text) => self.notifier.notify(text.into_bytes()),
            Event::ChildExit(_) | Event::Exit => {
                self.exited = true;
                untrack(self.pid);
                cx.notify();
            }
            // Clipboard, title, colors and bell are not supported yet.
            _ => {}
        }
    }

    pub fn write(&mut self, bytes: Vec<u8>) {
        // Typing jumps back to the live screen and drops the selection, like most terminals.
        let mut term = self.term.lock();
        term.scroll_display(Scroll::Bottom);
        term.selection = None;
        drop(term);
        self.notifier.notify(bytes);
    }

    /// Sends `text` as a paste, so apps (shells, Claude Code) insert it rather than run it.
    pub fn paste(&mut self, text: &str) {
        let mode = *self.term.lock().mode();
        let bytes = if mode.contains(TermMode::BRACKETED_PASTE) {
            // Strip ESC so pasted text can't close the bracket early and inject commands.
            let text = text.replace('\x1b', "");
            format!("\x1b[200~{text}\x1b[201~").into_bytes()
        } else {
            // Without bracketed paste, newlines must be sent as Enter (CR).
            text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
        };
        self.write(bytes);
    }

    /// Starts a new line in the app's input without submitting it (what shift+enter sends).
    /// Only when the app turned on bracketed paste, i.e. it's a line editor like Claude Code or
    /// zsh; elsewhere CR would run the line.
    pub fn new_line(&mut self) {
        if self.term.lock().mode().contains(TermMode::BRACKETED_PASTE) {
            self.write(b"\x1b\r".to_vec());
        }
    }

    pub fn resize(&mut self, size: WindowSize) {
        // WindowSize has no PartialEq; compare the fields that matter.
        if (size.num_cols, size.num_lines) == (self.size.num_cols, self.size.num_lines) {
            return;
        }
        self.size = size;
        self.term.lock().resize(TermSize::new(
            size.num_cols as usize,
            size.num_lines as usize,
        ));
        self.notifier.on_resize(size);
    }

    pub fn scroll(&mut self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }

    /// Starts a selection at visible cell (`col`, `row`); `side` is the half of the cell
    /// the pointer is on, so a drag can start between two characters.
    pub fn start_selection(&mut self, ty: SelectionType, col: usize, row: usize, side: Side) {
        let mut term = self.term.lock();
        let point = grid_point(&term, col, row);
        term.selection = Some(Selection::new(ty, point, side));
    }

    /// Extends the selection to visible cell (`col`, `row`).
    pub fn update_selection(&mut self, col: usize, row: usize, side: Side) {
        let mut term = self.term.lock();
        let point = grid_point(&term, col, row);
        if let Some(selection) = &mut term.selection {
            selection.update(point, side);
        }
    }

    /// Selected text; `None` when nothing is selected.
    pub fn selection_text(&self) -> Option<String> {
        self.term
            .lock()
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    /// Current directory of the foreground process (the shell, or the program it's running),
    /// which follows `cd`; `None` if it can't be read.
    pub fn current_dir(&self) -> Option<PathBuf> {
        process_cwd(self.foreground())
    }

    /// Pid of the foreground process group's leader: the shell, or the program it's running.
    pub fn foreground(&self) -> u32 {
        // The spawned pid alone isn't enough: on macOS the login shell runs under `login`.
        foreground_group(&self.pty).unwrap_or(self.pid)
    }

    /// Characters of visible row `row` (clamped), one per column; the second cell of a wide
    /// char is a space. Follows scrollback.
    pub fn row_chars(&self, row: usize) -> Vec<char> {
        row_chars(&self.term.lock(), row)
    }

    /// `row_chars` of every visible row.
    pub fn visible_rows(&self) -> Vec<Vec<char>> {
        let term = self.term.lock();
        (0..term.screen_lines())
            .map(|row| row_chars(&term, row))
            .collect()
    }

    /// Visible screen as plain text, one line per row.
    pub fn screen_text(&self) -> String {
        let term = self.term.lock();
        let mut text = String::new();
        let mut row = None;
        for cell in term.renderable_content().display_iter {
            if row.is_some_and(|row| row != cell.point.line) {
                text.push('\n');
            }
            row = Some(cell.point.line);
            text.push(cell.c);
        }
        text
    }

    /// Claude Code's suggested next prompt, greyed in its empty input after a turn: the dim
    /// text after `❯` on the cursor's row (the live screen, not scrollback); `None` without
    /// one. Read when a turn ends, not as it draws.
    pub fn prompt_suggestion(&self) -> Option<String> {
        let term = self.term.lock();
        let line = &term.grid()[term.grid().cursor.point.line];
        let cells: Vec<(char, bool)> = (0..term.columns())
            .map(|col| {
                let cell = &line[Column(col)];
                (cell.c, cell.flags.contains(Flags::DIM))
            })
            .collect();
        prompt_suggestion(&cells)
    }
}

// Claude Code's input prompt mark.
const INPUT_MARK: char = '❯';

/// The suggestion in Claude Code's input row `cells` (char, dim): after its `❯`, text all
/// dim (typed text isn't). Its hint of an empty session (`Try "…"`), dim too, isn't one.
pub fn prompt_suggestion(cells: &[(char, bool)]) -> Option<String> {
    let blank = |c: char| c.is_whitespace() || c == '\u{a0}';
    let start = cells.iter().position(|&(c, _)| !blank(c))?;
    if cells[start].0 != INPUT_MARK {
        return None;
    }
    let rest = &cells[start + 1..];
    let text: Vec<(char, bool)> = (rest.iter().copied())
        .skip_while(|&(c, _)| blank(c))
        .collect();
    let end = text.iter().rposition(|&(c, _)| !blank(c))? + 1;
    let text = &text[..end];
    if !text.iter().all(|&(c, dim)| dim || blank(c)) {
        return None;
    }
    let text: String = text.iter().map(|&(c, _)| c).collect();
    let hint = text.starts_with("Try \"") && text.ends_with('"');
    (!hint).then_some(text)
}

fn row_chars(term: &Term<Listener>, row: usize) -> Vec<char> {
    let line = &term.grid()[grid_point(term, 0, row).line];
    (0..term.columns())
        .map(|col| {
            let cell = &line[Column(col)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                ' '
            } else {
                cell.c
            }
        })
        .collect()
}

/// Grid point of visible cell (`col`, `row`), clamped to the screen; follows scrollback.
fn grid_point(term: &Term<Listener>, col: usize, row: usize) -> Point {
    let row = row.min(term.screen_lines() - 1);
    let col = col.min(term.columns() - 1);
    viewport_to_point(term.grid().display_offset(), Point::new(row, Column(col)))
}

/// Current directory of process `pid`; `None` if it can't be read.
#[cfg(target_os = "macos")]
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: a plain C struct of integers and char arrays, for which all zeroes is valid.
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    // SAFETY: the kernel writes at most `size` bytes into `info`, which is exactly that big.
    let written = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut info as *mut libc::proc_vnodepathinfo).cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // NUL-terminated path, split into chunks by libc for old-rustc compatibility.
    let path: Vec<u8> = info
        .pvi_cdir
        .vip_path
        .as_flattened()
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    (!path.is_empty()).then(|| PathBuf::from(std::ffi::OsString::from_vec(path)))
}

#[cfg(not(target_os = "macos"))]
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// Arguments process `pid` was started with, `argv[0]` first; `None` if they can't be read.
#[cfg(target_os = "macos")]
pub fn process_args(pid: u32) -> Option<Vec<String>> {
    // KERN_PROCARGS2: argc (i32), executable path, NUL padding, the NUL-separated args, then
    // the environment.
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    let mut buf = vec![0u8; 64 * 1024];
    let mut size = buf.len();
    // SAFETY: the kernel writes at most `size` bytes into `buf`, and sets `size` to how many.
    let result = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 || size < 4 {
        return None;
    }
    let argc = i32::from_ne_bytes(buf[..4].try_into().ok()?) as usize;
    let rest = &buf[4..size];
    let path_end = rest.iter().position(|&b| b == 0)?;
    let args_start = path_end + rest[path_end..].iter().position(|&b| b != 0)?;
    let args = rest[args_start..]
        .split(|&b| b == 0)
        .take(argc)
        .map(|arg| String::from_utf8_lossy(arg).into_owned());
    Some(args.collect())
}

#[cfg(not(target_os = "macos"))]
pub fn process_args(pid: u32) -> Option<Vec<String>> {
    let bytes = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    // Each arg ends with a NUL.
    let bytes = bytes.strip_suffix(&[0])?;
    let args = bytes
        .split(|&b| b == 0)
        .map(|arg| String::from_utf8_lossy(arg).into_owned());
    Some(args.collect())
}

/// Foreground process group on terminal `pty`; `None` if it can't be read.
fn foreground_group(pty: &std::fs::File) -> Option<u32> {
    use std::os::fd::AsRawFd;
    // SAFETY: tcgetpgrp only queries the terminal; `pty` is an open fd.
    let group = unsafe { libc::tcgetpgrp(pty.as_raw_fd()) };
    (group > 0).then_some(group as u32)
}

/// Hangs up each shell (spawned pid on its PTY) and whatever runs in front of it, until they
/// have exited (or a few seconds passed), like closing a terminal window does.
fn hang_up(mut shells: Vec<(u32, std::fs::File)>) {
    use std::os::fd::AsRawFd;
    for _ in 0..HANG_UP_TRIES {
        // SAFETY: kill only sends a signal (0: only checks the process exists). A negative pid
        // targets a process group: the spawned process leads its own session and group, the
        // foreground job leads its own. tcflush only drops queued terminal data.
        shells.retain(|(pid, pty)| unsafe {
            if libc::kill(*pid as libc::pid_t, 0) != 0 {
                return false;
            }
            let group = foreground_group(pty);
            // Nobody reads the PTY anymore, and an exiting process waits until its last output
            // has been read; dropping that output lets it finish.
            libc::tcflush(pty.as_raw_fd(), libc::TCIOFLUSH);
            if let Some(group) = group {
                libc::kill(-(group as libc::pid_t), libc::SIGHUP);
            }
            libc::kill(-(*pid as libc::pid_t), libc::SIGHUP);
            true
        });
        if shells.is_empty() {
            return;
        }
        std::thread::sleep(HANG_UP_INTERVAL);
    }
}

fn running() -> std::sync::MutexGuard<'static, Vec<(u32, std::fs::File)>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn track(pid: u32, pty: std::fs::File) {
    static AT_EXIT: Once = Once::new();
    // SAFETY: registers a plain function that runs once at `exit` (the app quitting, the test
    // harness finishing); it only locks `RUNNING`, sends signals and sleeps.
    AT_EXIT.call_once(|| unsafe {
        libc::atexit(hang_up_at_exit);
    });
    running().push((pid, pty));
}

fn untrack(pid: u32) {
    running().retain(|(running, _)| *running != pid);
}

extern "C" fn hang_up_at_exit() {
    hang_up(std::mem::take(&mut *running()));
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // Stops the PTY thread.
        let _ = self.notifier.0.send(Msg::Shutdown);
        // alacritty's PTY only signals the spawned process (`login` on macOS), then waits for it
        // with the PTY still open, so the shell never sees a hangup. `login` ignores the signal
        // while it starts the shell, which then outlived its panel; so keep hanging up until
        // the shell has started and quit. Exited, the pid may already belong to another process.
        if self.exited {
            return;
        }
        let pid = self.pid;
        if let Ok(pty) = self.pty.try_clone() {
            std::thread::spawn(move || {
                hang_up(vec![(pid, pty)]);
                untrack(pid);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A row as Claude Code draws it: `plain` then `dim` text, padded to 40 columns.
    fn row(plain: &str, dim: &str) -> Vec<(char, bool)> {
        let mut cells: Vec<(char, bool)> = (plain.chars().map(|c| (c, false)))
            .chain(dim.chars().map(|c| (c, true)))
            .collect();
        cells.resize(40, (' ', false));
        cells
    }

    #[test]
    fn the_suggestion_is_the_dim_text_after_the_input_mark() {
        assert_eq!(
            prompt_suggestion(&row("❯\u{a0}", "Now compare merge sort")),
            Some("Now compare merge sort".into())
        );
        assert_eq!(
            prompt_suggestion(&row("  ❯ ", "Run the tests")),
            Some("Run the tests".into())
        );
    }

    #[test]
    fn typed_text_an_empty_input_or_another_row_is_no_suggestion() {
        assert_eq!(prompt_suggestion(&row("❯ fix it", "")), None);
        assert_eq!(prompt_suggestion(&row("❯ ", "")), None);
        assert_eq!(prompt_suggestion(&row("❯ fix", " it")), None);
        assert_eq!(prompt_suggestion(&row("$ ", "dim")), None);
        assert_eq!(prompt_suggestion(&row("", "")), None);
    }

    #[test]
    fn the_empty_sessions_hint_is_no_suggestion() {
        let hint = row("❯ ", "Try \"refactor <filepath>\"");
        assert_eq!(prompt_suggestion(&hint), None);
    }
}
