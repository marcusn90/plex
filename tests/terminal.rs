use std::time::{Duration, Instant};

use alacritty_terminal::term::TermMode;
use alacritty_terminal::tty::Shell;
use gpui::{
    ClipboardItem, Entity, Focusable, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext,
    point, px,
};
use plex::panel::{NewTaskFrom, NewTaskFromSelection};
use plex::terminal::Terminal;
use plex::terminal_view::{Copy, Paste, TerminalView};

// Plain sh keeps tests independent of the user's shell config.
fn sh() -> Option<Shell> {
    Some(Shell::new("/bin/sh".into(), vec![]))
}

// The PTY runs on a real thread, so poll the screen instead of relying on the test executor.
fn wait_for_screen(cx: &mut TestAppContext, terminal: &Entity<Terminal>, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let screen = cx.read(|cx| terminal.read(cx).screen_text());
        if screen.contains(needle) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{needle:?} not found on screen:\n{screen}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn open_terminal_view(cx: &mut TestAppContext) -> (Entity<TerminalView>, &mut VisualTestContext) {
    cx.update(plex::init);
    let (view, cx) = cx.add_window_view(|_, cx| {
        let terminal = Terminal::spawn(sh(), std::env::temp_dir(), cx).unwrap();
        TerminalView::new(terminal, cx)
    });
    cx.update(|window, cx| window.focus(&view.focus_handle(cx)));
    (view, cx)
}

#[gpui::test]
fn shell_executes_written_commands(cx: &mut TestAppContext) {
    let terminal = cx.update(|cx| Terminal::spawn(sh(), std::env::temp_dir(), cx).unwrap());

    // Arithmetic is evaluated by the shell, so "plex-2" proves the command ran (not just echoed input).
    terminal.update(cx, |terminal, _| {
        terminal.write(b"echo plex-$((1+1))\r".to_vec())
    });
    wait_for_screen(cx, &terminal, "plex-2");
}

#[gpui::test]
fn shell_exit_is_reported(cx: &mut TestAppContext) {
    let terminal = cx.update(|cx| Terminal::spawn(sh(), std::env::temp_dir(), cx).unwrap());
    terminal.update(cx, |terminal, _| terminal.write(b"exit\r".to_vec()));

    let deadline = Instant::now() + Duration::from_secs(10);
    while !cx.read(|cx| terminal.read(cx).exited) {
        assert!(Instant::now() < deadline, "shell exit was not reported");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
}

fn is_running(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

// The login shell (`login` + shell on macOS) is what outlived closed panels: dropped while it
// was still starting, the hangup went nowhere.
#[gpui::test]
fn dropping_a_terminal_ends_its_shell_even_while_it_starts(cx: &mut TestAppContext) {
    for delay in [0, 10, 20, 30, 1000] {
        let terminal = cx.update(|cx| Terminal::spawn(None, std::env::temp_dir(), cx).unwrap());
        std::thread::sleep(Duration::from_millis(delay));
        let pid = cx.read(|cx| terminal.read(cx).foreground());
        drop(terminal);
        // Entities are released at the end of an update.
        cx.update(|_| {});

        let deadline = Instant::now() + Duration::from_secs(5);
        while is_running(pid) {
            assert!(
                Instant::now() < deadline,
                "shell {pid} still running after dropping its terminal {delay}ms after start"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

// Run by `exiting_ends_the_shells_of_open_terminals` in a child process: starts login shells
// and exits without dropping them, some still starting. `login` ignores a hangup only for a
// moment while it starts the shell, so the delays are close together to hit that window.
#[gpui::test]
#[ignore]
fn leak_terminals_then_exit(cx: &mut TestAppContext) {
    for delay in (0..40).step_by(2) {
        let terminal = cx.update(|cx| Terminal::spawn(None, std::env::temp_dir(), cx).unwrap());
        std::thread::sleep(Duration::from_millis(delay));
        println!("pid={}", cx.read(|cx| terminal.read(cx).foreground()));
        std::mem::forget(terminal);
    }
}

// Shells that outlived the test process, stuck starting on a closed PTY, had to be killed by
// hand: a dropped terminal's hangup thread dies at exit, and open terminals got none.
#[test]
fn exiting_ends_the_shells_of_open_terminals() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "leak_terminals_then_exit",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let pids: Vec<i32> = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("pid=")?.parse().ok())
        .collect();
    assert_eq!(pids.len(), 20, "{stdout}");

    // The spawned process leads its group, and the shell `login` starts stays in it.
    // SAFETY: signal 0 to a negative pid only checks that the process group exists.
    let alive = || -> Vec<i32> {
        (pids.iter().copied())
            .filter(|pid| unsafe { libc::kill(-pid, 0) == 0 })
            .collect()
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !alive().is_empty() {
        assert!(Instant::now() < deadline, "still running: {:?}", alive());
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
fn typing_in_view_reaches_shell(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal_view(cx);
    assert!(cx.debug_bounds("terminal").is_some());

    cx.simulate_input("echo typed$((2+3))");
    cx.simulate_keystrokes("enter");

    let terminal = cx.read(|cx| view.read(cx).terminal().clone());
    wait_for_screen(cx, &terminal, "typed5");
}

#[gpui::test]
fn macos_line_editing_keys_edit_the_shell_line(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal_view(cx);
    let terminal = cx.read(|cx| view.read(cx).terminal().clone());

    // Arithmetic only shows its result once the edited line runs.
    cx.simulate_input("cho line-$((4+5))");
    cx.simulate_keystrokes("cmd-left");
    cx.simulate_input("e");
    cx.simulate_keystrokes("enter");
    wait_for_screen(cx, &terminal, "line-9");

    // Alt-left moves back a word (it used to send ESC ESC [D).
    cx.simulate_input("echo $((3+3))word");
    cx.simulate_keystrokes("alt-left");
    cx.simulate_input("-");
    cx.simulate_keystrokes("enter");
    wait_for_screen(cx, &terminal, "6-word");

    // Alt-backspace deletes the word before the cursor.
    cx.simulate_input("echo kill-$((6+1)) junk");
    cx.simulate_keystrokes("alt-backspace enter");
    wait_for_screen(cx, &terminal, "kill-7");
    let screen = cx.read(|cx| terminal.read(cx).screen_text());
    assert!(!screen.contains("kill-7 junk"), "{screen}");
}

#[gpui::test]
fn paste_sends_clipboard_to_shell(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal_view(cx);

    cx.write_to_clipboard(ClipboardItem::new_string("echo pasted$((3+4))\n".into()));
    cx.dispatch_action(Paste);

    let terminal = cx.read(|cx| view.read(cx).terminal().clone());
    wait_for_screen(cx, &terminal, "pasted7");
}

fn scroll_up(cx: &mut VisualTestContext) {
    let position = cx.debug_bounds("terminal").unwrap().center();
    cx.simulate_event(ScrollWheelEvent {
        position,
        delta: ScrollDelta::Lines(point(0., 1.)),
        modifiers: Modifiers::none(),
        ..Default::default()
    });
}

// `cat -v` keeps the tty in canonical mode with echo, so whatever the wheel sends to the app is
// echoed back visibly (ESC shows as `^[`).
#[gpui::test]
fn wheel_sends_arrow_keys_to_alternate_screen_apps(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal_view(cx);
    let terminal = cx.read(|cx| view.read(cx).terminal().clone());

    terminal.update(cx, |terminal, _| {
        terminal.write(b"printf '\\033[?1049h'; cat -v\r".to_vec())
    });
    wait_until_mode(cx, &terminal, TermMode::ALT_SCREEN);
    scroll_up(cx);
    wait_for_screen(cx, &terminal, "^[[A");
}

#[gpui::test]
fn wheel_sends_mouse_reports_when_app_tracks_mouse(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal_view(cx);
    let terminal = cx.read(|cx| view.read(cx).terminal().clone());

    // Enable click tracking with SGR encoding, like full-screen TUIs do.
    terminal.update(cx, |terminal, _| {
        terminal.write(b"printf '\\033[?1000h\\033[?1006h'; cat -v\r".to_vec())
    });
    wait_until_mode(cx, &terminal, TermMode::SGR_MOUSE);
    scroll_up(cx);
    wait_for_screen(cx, &terminal, "^[[<64;");
}

fn wait_until_mode(cx: &mut TestAppContext, terminal: &Entity<Terminal>, mode: TermMode) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cx.read(|cx| terminal.read(cx).term.lock().mode().contains(mode)) {
        assert!(Instant::now() < deadline, "terminal never entered {mode:?}");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
}

/// Pointer position inside row `row` of the grid, `x` pixels from the grid's left edge.
fn row_position(cx: &mut VisualTestContext, row: usize, x: Pixels) -> Point<Pixels> {
    // Matches the view's padding and line height.
    let origin = cx.debug_bounds("terminal").unwrap().origin + point(px(8.), px(8.));
    point(origin.x + x, origin.y + px(18.) * row as f32 + px(9.))
}

fn mouse_down(cx: &mut VisualTestContext, position: Point<Pixels>, click_count: usize) {
    cx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::none(),
        click_count,
        first_mouse: false,
    });
}

fn mouse_up(cx: &mut VisualTestContext, position: Point<Pixels>) {
    cx.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::none(),
        click_count: 1,
    });
}

/// Runs `echo` printing "sel3" and returns the screen row it's printed on.
fn print_marker(cx: &mut VisualTestContext, terminal: &Entity<Terminal>) -> usize {
    // The typed command line reads `sel$((1+2))`, so only the output contains "sel3".
    terminal.update(cx, |terminal, _| {
        terminal.write(b"echo sel$((1+2))\r".to_vec())
    });
    wait_for_screen(cx, terminal, "sel3");
    let screen = cx.read(|cx| terminal.read(cx).screen_text());
    screen
        .lines()
        .position(|line| line.starts_with("sel3"))
        .unwrap()
}

#[gpui::test]
fn dragging_selects_text_and_cmd_c_copies_it(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal_view(cx);
    let terminal = cx.read(|cx| view.read(cx).terminal().clone());
    let row = print_marker(cx, &terminal);

    let start = row_position(cx, row, px(1.));
    let end = point(
        cx.debug_bounds("terminal").unwrap().right() - px(10.),
        start.y,
    );
    mouse_down(cx, start, 1);
    cx.simulate_event(MouseMoveEvent {
        position: end,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::none(),
    });
    mouse_up(cx, end);

    cx.simulate_keystrokes("cmd-c");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    // Trailing blank cells aren't copied.
    assert_eq!(copied.as_deref(), Some("sel3"));
}

#[gpui::test]
fn selection_offers_a_new_task_from_its_text(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal_view(cx);
    let terminal = cx.read(|cx| view.read(cx).terminal().clone());
    let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let sink = asked.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &NewTaskFrom, _| {
            sink.borrow_mut().push(event.0.clone())
        })
        .detach()
    });

    // Nothing selected: nothing to make a task of.
    cx.dispatch_action(NewTaskFromSelection);
    assert!(asked.borrow().is_empty());

    let row = print_marker(cx, &terminal);
    let start = row_position(cx, row, px(1.));
    let end = point(
        cx.debug_bounds("terminal").unwrap().right() - px(10.),
        start.y,
    );
    mouse_down(cx, start, 1);
    cx.simulate_event(MouseMoveEvent {
        position: end,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::none(),
    });
    mouse_up(cx, end);
    assert!(cx.read(|cx| view.read(cx).selection_actions_shown(cx)));

    let button = cx.debug_bounds("terminal-selection-task").unwrap();
    cx.simulate_click(button.center(), Modifiers::none());
    assert_eq!(*asked.borrow(), ["sel3"]);
    assert!(!cx.read(|cx| view.read(cx).selection_actions_shown(cx)));

    // ⌘⇧T does the same while the text is still selected.
    cx.simulate_keystrokes("cmd-shift-t");
    assert_eq!(*asked.borrow(), ["sel3", "sel3"]);

    // Typing clears the selection, and the buttons with it.
    mouse_down(cx, start, 2);
    mouse_up(cx, start);
    assert!(cx.read(|cx| view.read(cx).selection_actions_shown(cx)));
    cx.simulate_input("x");
    assert!(!cx.read(|cx| view.read(cx).selection_actions_shown(cx)));
}

#[gpui::test]
fn double_click_selects_word_and_typing_clears_selection(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal_view(cx);
    let terminal = cx.read(|cx| view.read(cx).terminal().clone());
    let row = print_marker(cx, &terminal);

    let position = row_position(cx, row, px(1.));
    mouse_down(cx, position, 2);
    mouse_up(cx, position);
    let selected = cx.read(|cx| terminal.read(cx).selection_text());
    assert_eq!(selected.as_deref(), Some("sel3"));

    cx.simulate_input("x");
    assert_eq!(cx.read(|cx| terminal.read(cx).selection_text()), None);

    // Nothing selected: copy leaves the clipboard alone.
    cx.write_to_clipboard(ClipboardItem::new_string("before".into()));
    cx.dispatch_action(Copy);
    let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(clipboard.as_deref(), Some("before"));
}

#[gpui::test]
fn current_dir_follows_cd(cx: &mut TestAppContext) {
    let start = std::env::temp_dir().canonicalize().unwrap();
    let terminal = cx.update(|cx| Terminal::spawn(sh(), start.clone(), cx).unwrap());
    let current = |cx: &mut TestAppContext| cx.read(|cx| terminal.read(cx).current_dir());
    assert_eq!(current(cx), Some(start));

    terminal.update(cx, |terminal, _| terminal.write(b"cd /\r".to_vec()));
    let deadline = Instant::now() + Duration::from_secs(10);
    while current(cx) != Some("/".into()) {
        assert!(Instant::now() < deadline, "cd was not picked up");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
}

#[gpui::test]
fn dropped_files_are_pasted_as_shell_escaped_paths(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal_view(cx);
    let dir = std::env::temp_dir().join(format!("plex-drop-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let first = dir.join("Screen Shot (1).txt");
    let second = dir.join("it's $HOME.txt");
    std::fs::write(&first, "first-dropped\n").unwrap();
    std::fs::write(&second, "second-dropped\n").unwrap();

    // The shell reading both files proves the escaping keeps each path one intact word.
    cx.simulate_input("cat ");
    view.update(cx, |view, cx| view.drop_paths(&[first, second], cx));
    cx.simulate_keystrokes("enter");

    let terminal = cx.read(|cx| view.read(cx).terminal().clone());
    wait_for_screen(cx, &terminal, "second-dropped");
    let screen = cx.read(|cx| terminal.read(cx).screen_text());
    assert!(screen.contains("first-dropped"), "{screen}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn new_line_sends_shift_enter_only_to_line_editors(cx: &mut TestAppContext) {
    let (view, cx) = open_terminal_view(cx);
    let terminal = cx.read(|cx| view.read(cx).terminal().clone());

    // Without bracketed paste (plain `sh`) CR would run the line, so nothing is sent.
    terminal.update(cx, |terminal, _| {
        terminal.write(b"echo plex-".to_vec());
        terminal.new_line();
        terminal.write(b"kept\r".to_vec());
    });
    wait_for_screen(cx, &terminal, "plex-kept");

    // `cat -v` echoes what the app gets: the paste brackets, then ESC CR (CR ends the line).
    terminal.update(cx, |terminal, _| {
        terminal.write(b"printf '\\033[?2004h'; cat -v\r".to_vec())
    });
    wait_until_mode(cx, &terminal, TermMode::BRACKETED_PASTE);
    terminal.update(cx, |terminal, _| {
        terminal.paste("sent");
        terminal.new_line();
    });
    wait_for_screen(cx, &terminal, "sent^[[201~^[");
}

#[gpui::test]
fn steady_output_redraws_at_most_about_60_times_a_second(cx: &mut TestAppContext) {
    let terminal = cx.update(|cx| Terminal::spawn(sh(), std::env::temp_dir(), cx).unwrap());
    let notifies = std::rc::Rc::new(std::cell::Cell::new(0));
    let _subscription = cx.update(|cx| {
        let notifies = notifies.clone();
        cx.observe(&terminal, move |_, _| notifies.set(notifies.get() + 1))
    });
    terminal.update(cx, |terminal, _| {
        terminal.write(b"yes plex-flood\r".to_vec())
    });
    // Several lines of it, not just the typed command.
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.read(|cx| {
        terminal
            .read(cx)
            .screen_text()
            .matches("plex-flood")
            .count()
    }) < 3
    {
        assert!(Instant::now() < deadline, "`yes` never printed");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }

    // Polled as fast as possible: unpaced, nearly every poll would find new output.
    notifies.set(0);
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(500) {
        cx.run_until_parked();
    }
    let count = notifies.get();
    // ~31 at one per 16ms; slack for timer jitter.
    assert!((5..=45).contains(&count), "{count} redraws in 500ms");

    // Ctrl-C stops `yes`; it isn't killed by the drop.
    terminal.update(cx, |terminal, _| terminal.write(b"\x03".to_vec()));
}

// Paths to files on screen are drawn as links without hovering; look-alikes aren't.
#[gpui::test]
fn paths_to_files_are_shown_as_links(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("plex-links-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/a.rs"), "fn a() {}\n").unwrap();
    cx.update(plex::init);
    let start = dir.clone();
    let (view, cx) = cx.add_window_view(|_, cx| {
        let terminal = Terminal::spawn(sh(), start, cx).unwrap();
        TerminalView::new(terminal, cx)
    });
    let terminal = cx.read(|cx| view.read(cx).terminal().clone());
    terminal.update(cx, |terminal, _| {
        terminal.write(b"echo see src/a.rs:3, e.g. src/missing.rs\r".to_vec())
    });
    wait_for_screen(cx, &terminal, "see src/a.rs:3");

    let deadline = Instant::now() + Duration::from_secs(10);
    let links = loop {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let links: Vec<String> = cx.read(|cx| {
            view.read(cx)
                .links()
                .into_iter()
                .map(String::from)
                .collect()
        });
        if !links.is_empty() || Instant::now() > deadline {
            break links;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // The typed command and its output.
    assert!(!links.is_empty());
    assert!(links.iter().all(|link| link == "src/a.rs"), "{links:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn process_args_are_this_process_args() {
    let args = plex::terminal::process_args(std::process::id()).unwrap();
    assert_eq!(args, std::env::args().collect::<Vec<_>>());
}
