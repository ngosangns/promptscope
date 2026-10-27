//! The tray popover: the live sessions, urgent first, with the numbers a
//! glance needs. A click opens the full window on that session.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Entity, FocusHandle, IntoElement, KeyDownEvent, Render, ScrollHandle,
    SharedString, Subscription, Window, div, prelude::*, px,
};

use ely_gpui_component::layout::ScrollArea;
use ely_gpui_component::primitives::Tooltip;
use ns_ui::{awareness, icon, quiet_button, theme};

use crate::agent_mark;
use crate::live::{LiveCenter, LiveSession, LiveState, age_text};
use crate::ui;

/// Focus can settle for a moment after the popover appears (the app is still
/// activating, or the window is not yet key), so ignore focus loss that early.
const FOCUS_GRACE: Duration = Duration::from_millis(500);

pub struct LivePanel {
    live: Entity<LiveCenter>,
    focus: FocusHandle,
    rows_scroll: ScrollHandle,
    opened_at: Instant,
    _observe: Subscription,
    _focus_out: Subscription,
}

impl LivePanel {
    pub fn new(live: Entity<LiveCenter>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let this = cx.weak_entity();
        let focus_out = window.on_focus_out(&focus, cx, move |_, window, cx| {
            if let Some(this) = this.upgrade() {
                this.update(cx, |panel, cx| {
                    if panel.opened_at.elapsed() >= FOCUS_GRACE {
                        panel.close(window, cx);
                    }
                });
            }
        });
        let observe = cx.observe(&live, |_, _, cx| cx.notify());
        Self {
            live,
            focus,
            rows_scroll: ScrollHandle::new(),
            opened_at: Instant::now(),
            _observe: observe,
            _focus_out: focus_out,
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.live.update(cx, |live, _| live.panel_closed());
        window.remove_window();
    }

    fn row(index: usize, session: &LiveSession, cx: &mut Context<Self>) -> AnyElement {
        let palette = theme();
        let (fg, bg) = state_colors(session.state, &palette);
        let title = ui::clip(&session.title, 44);
        let cwd = ns_ui::display_path(&session.cwd);
        let meta = meta_line(session);
        let hint = format!(
            "{}\n{}\n{}\n{}",
            session.title, session.source, session.cwd, meta
        );
        let target = session.target();
        let state = session.state.label();

        div()
            .id(SharedString::from(format!("live-row-{index}")))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_2()
            .rounded_md()
            .cursor_pointer()
            .hover(|style| style.bg(palette.hover))
            .tooltip(Tooltip::text(hint))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.live
                    .update(cx, |live, cx| live.open_session(target.clone(), cx));
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(palette.muted)
                    .child(icon(agent_mark(&session.source))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .text_sm()
                            .text_color(palette.text)
                            .truncate()
                            .child(title),
                    )
                    .child(div().text_xs().text_color(palette.muted).truncate().child(
                        if cwd.is_empty() {
                            meta.clone()
                        } else {
                            format!("{cwd} · {meta}")
                        },
                    )),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px_1()
                    .py_0p5()
                    .rounded_sm()
                    .bg(bg)
                    .text_xs()
                    .text_color(fg)
                    .child(state),
            )
            .into_any_element()
    }
}

impl Render for LivePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme();
        let (rows, needs_update, status) = {
            let live = self.live.read(cx);
            (
                live.rows()
                    .into_iter()
                    .cloned()
                    .collect::<Vec<LiveSession>>(),
                live.needs_update(),
                live.status().label(),
            )
        };

        let mut body = div().size_full().flex().flex_col().gap_0p5().px_1();
        if needs_update {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_2()
                    .py_2()
                    .child(awareness("Update promptscope to watch live sessions."))
                    .child(quiet_button(
                        "live-settings",
                        "settings",
                        "Open Settings",
                        cx.listener(|this, _, _, cx| {
                            this.live.update(cx, |live, cx| live.open_settings(cx));
                        }),
                    )),
            );
        } else if rows.is_empty() {
            body = body.child(div().px_2().py_3().child(awareness(if status == "live" {
                "No coding-agent session is active."
            } else {
                "Waiting for the session watcher…"
            })));
        } else {
            let list = rows
                .iter()
                .enumerate()
                .fold(div().flex().flex_col(), |list, (index, session)| {
                    list.child(Self::row(index, session, cx))
                });
            body = body.child(
                ScrollArea::new("live-rows")
                    .vertical()
                    .track_scroll(&self.rows_scroll)
                    .w_full()
                    .flex_1()
                    .min_h(px(0.))
                    .child(list),
            );
        }

        let count = if rows.is_empty() {
            String::new()
        } else {
            ui::plural(rows.len(), "session")
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.panel)
            .border_1()
            .border_color(palette.border)
            .rounded_lg()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                }
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(palette.text)
                            .child("Live sessions"),
                    )
                    .child(div().text_xs().text_color(palette.muted).child(count))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("live-close")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.))
                            .rounded_md()
                            .cursor_pointer()
                            .text_sm()
                            .text_color(palette.muted)
                            .hover(|style| style.bg(palette.hover).text_color(palette.text))
                            .tooltip(Tooltip::text("Close live panel"))
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                            .child("×"),
                    ),
            )
            .child(div().flex_1().min_h(px(0.)).child(body))
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .id("live-open-app")
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_1()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(palette.accent)
                            .hover(|style| style.bg(palette.hover))
                            .tooltip(Tooltip::text("Open the full library window"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.live.update(cx, |live, cx| live.open_main(None, cx));
                            }))
                            .child(icon("grid"))
                            .child("Open Promptscope"),
                    )
                    .child(
                        div()
                            .id("live-settings-icon")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(22.))
                            .rounded_md()
                            .cursor_pointer()
                            .text_color(palette.muted)
                            .hover(|style| style.bg(palette.hover).text_color(palette.text))
                            .tooltip(Tooltip::text("Open Promptscope settings"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.live.update(cx, |live, cx| live.open_settings(cx));
                            }))
                            .child(icon("settings")),
                    ),
            )
    }
}

fn state_colors(state: LiveState, palette: &ns_ui::Theme) -> (gpui::Rgba, gpui::Rgba) {
    match state {
        LiveState::Error => (palette.err, palette.err_bg),
        LiveState::Stalled => (palette.warn, palette.warn_bg),
        LiveState::Working => (palette.accent, palette.selected),
        LiveState::Starting => (palette.ok, palette.ok_bg),
        _ => (palette.muted, palette.editor),
    }
}

/// `~12.4k · 42% ctx · tool Bash · 8 s ago`, with the parts a provider did not
/// record left out.
fn meta_line(session: &LiveSession) -> String {
    let mut parts = Vec::new();
    if let Some(tokens) = session.prompt_tokens {
        parts.push(format!("~{} tok", crate::count(tokens as f64)));
    }
    if let Some(percent) = session.context_percent {
        parts.push(format!("{}% ctx", percent.round() as i64));
    }
    parts.push(session.action());
    if let Some(idle) = session.idle_ms {
        parts.push(format!("{} ago", age_text(idle)));
    }
    parts.join(" · ")
}
