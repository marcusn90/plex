mod common;

use std::time::Duration;

use common::{TempDir, click, wait_until};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::agent_hook;
use plex::notifications::{Kind, MAX_NOTIFICATIONS, Notifications};
use plex::paths::working_dir;
use plex::workspace::NewTerminal;
use plex::{Workspace, Workspaces};
use uuid::Uuid;

fn push(notifications: &Entity<Notifications>, text: &str, cx: &mut TestAppContext) {
    let workspace = (notifications.entity_id(), "ws".to_string());
    notifications.update(cx, |n, cx| {
        n.push(
            Kind::NeedsYou,
            workspace,
            text.into(),
            None,
            None,
            false,
            cx,
        )
    });
}

#[gpui::test]
fn keeps_the_newest_twenty(cx: &mut TestAppContext) {
    let notifications = cx.new(|_| Notifications::default());
    for i in 0..=MAX_NOTIFICATIONS {
        push(&notifications, &format!("n{i}"), cx);
    }
    notifications.read_with(cx, |n, _| {
        assert_eq!(n.len(), MAX_NOTIFICATIONS);
        let texts: Vec<_> = n.all().map(|n| n.text.as_str()).collect();
        assert_eq!(texts.first(), Some(&"n20"));
        // The first one was dropped.
        assert_eq!(texts.last(), Some(&"n1"));
    });
}

#[gpui::test]
fn unseen_until_marked_seen(cx: &mut TestAppContext) {
    let notifications = cx.new(|_| Notifications::default());
    push(&notifications, "a", cx);
    push(&notifications, "b", cx);
    notifications.read_with(cx, |n, _| {
        assert_eq!(n.unseen(), 2);
        assert!(n.any_unseen());
    });
    notifications.update(cx, |n, cx| n.mark_all_seen(cx));
    push(&notifications, "c", cx);
    notifications.read_with(cx, |n, _| assert_eq!(n.unseen(), 1));
    notifications.update(cx, |n, cx| n.clear(cx));
    notifications.read_with(cx, |n, _| {
        assert!(n.is_empty());
        assert!(!n.any_unseen());
    });
}

#[gpui::test]
fn unseen_one_for_a_task_is_replaced_by_its_next_of_the_same_kind(cx: &mut TestAppContext) {
    let notifications = cx.new(|_| Notifications::default());
    let push_task = |kind, text: &str, task: &str, cx: &mut TestAppContext| {
        let workspace = (notifications.entity_id(), "ws".to_string());
        notifications.update(cx, |n, cx| {
            n.push(
                kind,
                workspace,
                text.into(),
                None,
                Some(task.into()),
                false,
                cx,
            )
        });
    };
    let texts = |cx: &mut TestAppContext| {
        notifications.read_with(cx, |n, _| {
            n.all().map(|n| n.text.clone()).collect::<Vec<_>>()
        })
    };
    push_task(Kind::NeedsYou, "T-1 plan ready", "T-1", cx);
    push_task(Kind::NeedsYou, "T-1 lead asks", "T-1", cx);
    assert_eq!(texts(cx), ["T-1 lead asks"]);
    // Another kind, another task, or one already seen stay.
    push_task(Kind::Finished, "T-1 done", "T-1", cx);
    push_task(Kind::NeedsYou, "T-2 plan ready", "T-2", cx);
    notifications.update(cx, |n, cx| n.mark_all_seen(cx));
    push_task(Kind::NeedsYou, "T-1 agent asks", "T-1", cx);
    assert_eq!(
        texts(cx),
        [
            "T-1 agent asks",
            "T-2 plan ready",
            "T-1 done",
            "T-1 lead asks"
        ]
    );
    // Ones about no task never replace each other.
    push(&notifications, "a", cx);
    push(&notifications, "b", cx);
    assert_eq!(texts(cx).len(), 6);
}

fn texts(workspaces: &Entity<Workspaces>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        let notifications = workspaces.read(cx).notifications().read(cx);
        notifications.all().map(|n| n.text.clone()).collect()
    })
}

// The hooks are run by the real `claude` only; here the status file is written by the same
// code `plex --hook` runs, for a stand-in agent panel.
#[gpui::test]
fn agent_needing_you_is_notified_once_and_opens_from_the_bell(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    cx.update(plex::init);
    let (workspaces, cx) = cx.add_window_view(|window, cx| {
        Workspaces::new(Workspace::with_shell, working_dir(), window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let ws = cx.read(|cx| workspaces.read(cx).active_workspace().clone());
    let agents = tmp.0.join("agents");
    let session = Uuid::new_v4();
    let file = agent_hook::events_file(&agents, session);
    let report = |event: &str| {
        let input = format!(r#"{{"session_id":"{session}","hook_event_name":"{event}"}}"#);
        agent_hook::handle(&input, &file).unwrap();
    };
    let agent = ws.update_in(cx, |ws, window, cx| {
        ws.set_agents_dir(agents.clone());
        let root = ws.root().to_path_buf();
        let id = ws.open_agent("Claude", "true", root, window, cx).unwrap();
        ws.add_agent(id, session, window, cx);
        id
    });
    // Focus elsewhere, so the agent isn't being looked at.
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    wait_until(cx, "status folder", |_| agents.is_dir());

    report("UserPromptSubmit");
    wait_until(cx, "working", |cx| {
        cx.read(|cx| ws.read(cx).agent_status(agent)) == Some(agent_hook::Status::Working)
    });
    assert!(texts(&workspaces, cx).is_empty());
    assert!(cx.debug_bounds("notifications-dot").is_none());

    report("PermissionRequest");
    wait_until(cx, "notified", |cx| !texts(&workspaces, cx).is_empty());
    assert_eq!(texts(&workspaces, cx), ["Claude needs you"]);
    assert!(cx.debug_bounds("notifications-dot").is_some());

    // The same report again, or another agent's file, isn't news.
    report("PermissionRequest");
    std::fs::write(agents.join("other.json"), "{}").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(texts(&workspaces, cx).len(), 1);

    // The bell lists it; opening it is seeing it.
    click(cx, "notifications-button");
    assert!(cx.read(|cx| workspaces.read(cx).notifications_open()));
    assert!(cx.debug_bounds("notification-1").is_some());
    assert!(!cx.read(|cx| workspaces.read(cx).notifications().read(cx).any_unseen()));

    // Clicking it closes the list and focuses the agent.
    click(cx, "notification-1");
    assert!(!cx.read(|cx| workspaces.read(cx).notifications_open()));
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(agent));

    // Looked at: finishing then isn't news; Escape closes the list; Clear empties it.
    report("Stop");
    wait_until(cx, "done", |cx| {
        cx.read(|cx| ws.read(cx).agent_status(agent)).is_none()
    });
    assert_eq!(texts(&workspaces, cx).len(), 1);
    click(cx, "notifications-button");
    cx.simulate_keystrokes("escape");
    assert!(!cx.read(|cx| workspaces.read(cx).notifications_open()));
    click(cx, "notifications-button");
    click(cx, "notifications-clear");
    assert!(texts(&workspaces, cx).is_empty());
}

#[gpui::test]
fn agent_finishing_elsewhere_is_notified(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    cx.update(plex::init);
    let (workspaces, cx) = cx.add_window_view(|window, cx| {
        Workspaces::new(Workspace::with_shell, working_dir(), window, cx)
    });
    cx.update(|window, _| window.activate_window());
    let ws = cx.read(|cx| workspaces.read(cx).active_workspace().clone());
    let agents = tmp.0.join("agents");
    let session = Uuid::new_v4();
    let file = agent_hook::events_file(&agents, session);
    let report = |event: &str| {
        let input = format!(r#"{{"session_id":"{session}","hook_event_name":"{event}"}}"#);
        agent_hook::handle(&input, &file).unwrap();
    };
    ws.update_in(cx, |ws, window, cx| {
        ws.set_agents_dir(agents.clone());
        let root = ws.root().to_path_buf();
        let id = ws.open_agent("Claude", "true", root, window, cx).unwrap();
        ws.add_agent(id, session, window, cx);
    });
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    wait_until(cx, "status folder", |_| agents.is_dir());

    report("UserPromptSubmit");
    std::thread::sleep(Duration::from_millis(200));
    cx.run_until_parked();
    report("Stop");
    wait_until(cx, "notified", |cx| !texts(&workspaces, cx).is_empty());
    assert_eq!(texts(&workspaces, cx), ["Claude finished"]);
    let kind = cx.read(|cx| {
        workspaces
            .read(cx)
            .notifications()
            .read(cx)
            .all()
            .next()
            .unwrap()
            .kind
    });
    assert_eq!(kind, Kind::Finished);
}
