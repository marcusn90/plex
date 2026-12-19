//! Status bar readout of what Plex itself uses (`usage`), sampled every few seconds. Its own
//! view so a new sample redraws only it, not the whole window's state (`Workspaces` saves on
//! every change).

use std::time::Duration;

use gpui::{Context, Window, div, prelude::*, rgb};

use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::usage::{self, Usage};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(2);

pub struct UsageView {
    // `None` until the first sample is in.
    usage: Option<Usage>,
}

impl UsageView {
    /// Starts sampling right away (memory shows at once, CPU and GPU after the next sample);
    /// stops with the view.
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            let mut last = cx.background_spawn(async { usage::sample() }).await;
            let mut shown = usage::first(&last);
            loop {
                if this
                    .update(cx, |this, cx| this.set_usage(shown, cx))
                    .is_err()
                {
                    break;
                }
                // Real time, like the terminal's own redraw timer; tests don't drive it.
                smol::Timer::after(SAMPLE_INTERVAL).await;
                let next = cx.background_spawn(async { usage::sample() }).await;
                shown = usage::usage(&last, &next);
                last = next;
            }
        })
        .detach();
        Self { usage: None }
    }

    pub fn usage(&self) -> Option<&Usage> {
        self.usage.as_ref()
    }

    pub fn set_usage(&mut self, usage: Usage, cx: &mut Context<Self>) {
        if self.usage.as_ref() != Some(&usage) {
            self.usage = Some(usage);
            cx.notify();
        }
    }
}

impl Render for UsageView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let Some(usage) = &self.usage else {
            return div().into_any_element();
        };
        let mut parts = vec![format!("CPU {:.0}%", usage.cpu)];
        if let Some(gpu) = usage.gpu {
            parts.push(format!("GPU {gpu:.0}%"));
        }
        parts.push(format!("Mem {}", usage::format_bytes(usage.memory)));
        div()
            .id("usage")
            .debug_selector(|| "status-usage".into())
            .px_1p5()
            .text_color(rgb(theme.text_muted))
            .tooltip(Tooltip::text(
                "What Plex itself uses (not its terminals' shells and agents): CPU and GPU \
                 over the last 2s (CPU 100% is one core), memory now",
            ))
            .child(parts.join("  ·  "))
            .into_any_element()
    }
}
