//! The tray popover: the live sessions, urgent first, with the numbers a
//! glance needs. A click opens the full window on that session.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};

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
        let title = session.title.clone();
        let cwd = ns_ui::display_path(&session.cwd);
        let meta = meta_line(session);
        let line = if cwd.is_empty() {
            meta.clone()
        } else {
            format!("{cwd} · {meta}")
        };
        let hint = format!(
            "{}\n{}\n{}\n{}",
            session.title, session.source, session.cwd, meta
        );
        let target = session.target();
        let state = session.state.label();
        let row = ListItem::new(SharedString::from(format!("live-row-{index}")))
            .accessibility_label(format!("{title}, {state}, {line}"))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.live
                    .update(cx, |live, cx| live.open_session(target.clone(), cx));
            }))
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(ui::agent_icon(&session.source))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().w_full().truncate().text_sm().child(title))
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(line),
                            ),
                    )
                    .child(state_tag(session.state, cx).small().child(state)),
            );
        ui::tip(SharedString::from(format!("live-tip-{index}")), hint, row).into_any_element()
    }
}

impl Render for LivePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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

        let mut body = v_flex().w_full().p_1().gap_1();
        if needs_update {
            body = body.child(
                v_flex()
                    .gap_2()
                    .p_2()
                    .child(
                        Alert::warning("live-update", "Update promptscope to watch live sessions.")
                            .small(),
                    )
                    .child(
                        Button::new("live-settings")
                            .small()
                            .outline()
                            .label("Open Settings")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.live.update(cx, |live, cx| live.open_settings(cx));
                            })),
                    ),
            );
        } else if rows.is_empty() {
            body = body.child(crate::views::empty(
                "Nothing running",
                if status == "live" {
                    "No coding-agent session is active."
                } else {
                    "Waiting for the session watcher…"
                },
            ));
        } else {
            for (index, session) in rows.iter().enumerate() {
                body = body.child(Self::row(index, session, cx));
            }
        }

        let count = if rows.is_empty() {
            String::new()
        } else {
            ui::plural(rows.len(), "session")
        };

        v_flex()
            .size_full()
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius_lg)
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                }
            }))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().text_sm().font_semibold().child("Live sessions"))
                    .child(ui::note(count, cx))
                    .child(div().flex_1())
                    .child(
                        Button::new("live-close")
                            .xsmall()
                            .ghost()
                            .icon(IconName::X)
                            .tooltip("Close live panel")
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
            .child(
                div()
                    .id("live-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.rows_scroll)
                    .child(body),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .justify_between()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("live-open-app")
                            .small()
                            .link()
                            .icon(IconName::LayoutGrid)
                            .label("Open Promptscope")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.live.update(cx, |live, cx| live.open_main(None, cx));
                            })),
                    )
                    .child(
                        Button::new("live-settings-icon")
                            .small()
                            .ghost()
                            .icon(IconName::Settings)
                            .tooltip("Open Promptscope settings")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.live.update(cx, |live, cx| live.open_settings(cx));
                            })),
                    ),
            )
    }
}

fn state_tag(state: LiveState, cx: &App) -> Tag {
    match state {
        LiveState::Error => ns_ui::soft_tag(ns_ui::Tone::Err, cx),
        LiveState::Stalled => ns_ui::soft_tag(ns_ui::Tone::Warn, cx),
        LiveState::Working => ns_ui::soft_tag(ns_ui::Tone::Accent, cx),
        LiveState::Starting => ns_ui::soft_tag(ns_ui::Tone::Ok, cx),
        _ => Tag::secondary(),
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
