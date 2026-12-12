use gpui::{AppContext, TestAppContext};
use plex::status::{Level, MAX_MESSAGES, Messages};

#[gpui::test]
fn repeats_dismiss_and_clear(cx: &mut TestAppContext) {
    let messages = cx.new(|_| Messages::default());
    messages.update(cx, |m, cx| {
        m.push(Level::Error, None, "a", cx);
        m.push(Level::Error, None, "a", cx);
        m.push(Level::Warning, None, "w", cx);
        m.push(Level::Error, None, "b", cx);
    });
    messages.read_with(cx, |m, _| {
        let errors: Vec<_> = m
            .of(Level::Error)
            .map(|m| (m.text.as_str(), m.count))
            .collect();
        assert_eq!(errors, [("b", 1), ("a", 2)]);
        assert_eq!(m.count(Level::Warning), 1);
        assert!(m.unseen(Level::Error));
    });

    messages.update(cx, |m, cx| m.mark_seen(Level::Error, cx));
    messages.read_with(cx, |m, _| {
        assert!(!m.unseen(Level::Error));
        assert!(m.unseen(Level::Warning));
    });
    // Coming again makes it unseen again.
    messages.update(cx, |m, cx| m.push(Level::Error, None, "b", cx));
    messages.read_with(cx, |m, _| assert!(m.unseen(Level::Error)));

    let id = messages.read_with(cx, |m, _| m.last(Level::Error).unwrap().id);
    messages.update(cx, |m, cx| m.dismiss(id, cx));
    messages.read_with(cx, |m, _| {
        assert_eq!(m.last(Level::Error).unwrap().text, "a")
    });
    messages.update(cx, |m, cx| m.clear(Level::Error, cx));
    messages.read_with(cx, |m, _| {
        assert_eq!(m.count(Level::Error), 0);
        assert_eq!(m.count(Level::Warning), 1);
    });
}

#[gpui::test]
fn keeps_a_bounded_history(cx: &mut TestAppContext) {
    let messages = cx.new(|_| Messages::default());
    messages.update(cx, |m, cx| {
        for n in 0..MAX_MESSAGES + 5 {
            m.push(Level::Info, None, n.to_string(), cx);
        }
    });
    messages.read_with(cx, |m, _| {
        assert_eq!(m.count(Level::Info), MAX_MESSAGES);
        assert_eq!(
            m.last(Level::Info).unwrap().text,
            (MAX_MESSAGES + 4).to_string()
        );
    });
}

#[gpui::test]
fn counts_pushes_for_the_flash(cx: &mut TestAppContext) {
    let messages = cx.new(|_| Messages::default());
    messages.read_with(cx, |m, _| assert_eq!(m.last_push(), None));
    messages.update(cx, |m, cx| {
        m.push(Level::Warning, None, "w", cx);
        m.push(Level::Error, None, "e", cx);
    });
    messages.read_with(cx, |m, _| {
        assert_eq!(m.last_push(), Some((2, Level::Error)))
    });
    // A repeat only bumps the count, but flashes again.
    messages.update(cx, |m, cx| m.push(Level::Error, None, "e", cx));
    messages.read_with(cx, |m, _| {
        assert_eq!(m.last_push(), Some((3, Level::Error)))
    });
}
