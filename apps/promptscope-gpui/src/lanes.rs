//! Marks on labelled lanes along one axis: Replay's sessions over time and a
//! session's events on the Timeline tab. Custom, because Kit 1.1.0 has no
//! timeline or Gantt part.

use std::rc::Rc;

use gpui::{
    App, Div, Hsla, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
    relative,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};

/// One lane's height. Three dot slots fit inside it.
const LANE_HEIGHT: f32 = 30.0;

pub(crate) struct Mark {
    /// Handed back to `on_pick`.
    pub(crate) key: usize,
    /// Where the mark starts, as a share of the axis.
    pub(crate) from: f32,
    /// Where it ends; `None` draws a dot.
    pub(crate) to: Option<f32>,
    /// The sub-row a dot sits in, 0 to 2.
    pub(crate) slot: usize,
    pub(crate) color: Hsla,
    pub(crate) selected: bool,
    pub(crate) tip: String,
}

pub(crate) struct Lane {
    pub(crate) label: String,
    pub(crate) color: Hsla,
    pub(crate) marks: Vec<Mark>,
}

/// What a click on a mark does with its key.
pub(crate) type OnPick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The lanes, a cursor line when there is one, and the axis labels under
/// them. `stacked` puts each label above its lane, for a narrow page.
pub(crate) fn view(
    id: &'static str,
    lanes: Vec<Lane>,
    cursor: Option<f32>,
    axis: Vec<String>,
    stacked: bool,
    on_pick: OnPick,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let mut labels = v_flex().w_32().flex_shrink_0();
    let mut tracks = v_flex().w_full().min_w_0().relative();
    for (lane_ix, lane) in lanes.into_iter().enumerate() {
        let label = h_flex()
            .id(SharedString::from(format!("{id}-lane-{lane_ix}")))
            .when(!stacked, |label| label.h(px(LANE_HEIGHT)))
            .px_1()
            .gap_1p5()
            .text_xs()
            .child(
                div()
                    .size_1p5()
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(lane.color),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(muted)
                    .child(lane.label.clone()),
            )
            .tooltip({
                let text = SharedString::from(lane.label);
                move |window, cx| Tooltip::new(text.clone()).build(window, cx)
            });
        if stacked {
            tracks = tracks.child(label);
        } else {
            labels = labels.child(label);
        }
        let mut track = div()
            .relative()
            .w_full()
            .h(px(LANE_HEIGHT))
            .border_b_1()
            .border_color(theme.border.opacity(0.5));
        for share in [0.25_f32, 0.5, 0.75] {
            track = track.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(share))
                    .w_px()
                    .bg(theme.border.opacity(0.35)),
            );
        }
        for mark in lane.marks {
            let on_pick = on_pick.clone();
            let tip = SharedString::from(mark.tip);
            let key = mark.key;
            let dot = div()
                .id(SharedString::from(format!("{id}-mark-{key}")))
                .absolute()
                .cursor_pointer()
                .bg(mark.color)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(move |_, window, cx| on_pick(key, window, cx));
            let dot = match mark.to {
                Some(to) => dot
                    .left(relative(mark.from))
                    .w(relative((to - mark.from).max(0.)))
                    .min_w(px(3.))
                    .top_1p5()
                    .h_4()
                    .rounded_sm(),
                None => {
                    let size = if mark.selected { 10. } else { 7. };
                    let share = mark.from.min(0.998);
                    dot.left(relative(share))
                        // The later the mark, the more of the dot sits left of
                        // its time, so the newest one stays inside the track.
                        .ml(px(-size * share))
                        .top(px(4.0 + mark.slot as f32 * 8.0))
                        .size(px(size))
                        .rounded_full()
                }
            };
            track = track.child(dot.when(mark.selected, |dot| {
                dot.border_1().border_color(theme.foreground)
            }));
        }
        tracks = tracks.child(track);
    }
    if let Some(cursor) = cursor {
        tracks = tracks.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(cursor))
                .w_px()
                .bg(theme.primary),
        );
    }
    let axis = h_flex()
        .justify_between()
        .pt_1()
        .text_xs()
        .text_color(muted)
        .children(axis.into_iter().map(|label| div().flex_none().child(label)));
    let track_col = v_flex().flex_1().min_w_0().child(tracks).child(axis);
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap_3()
        .when(!stacked, |row| row.child(labels))
        .child(track_col)
}

/// How many gaps the axis is cut into: as many of 4, 2 or 1 as leave the
/// labels, `chars` long each, apart in `width` pixels.
pub(crate) fn axis_steps(width: f32, chars: usize) -> usize {
    let label = chars as f32 * 7.5 + 12.;
    [4, 2]
        .into_iter()
        .find(|steps| (*steps as f32 + 1.) * label <= width)
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_axis_never_draws_more_labels_than_fit() {
        // "Dec 24 09:00" is 12 characters, the 6-hour range's "09:00" is 5.
        for chars in [5, 12] {
            let label = chars as f32 * 7.5;
            let mut last = 0;
            for width in 230..1600 {
                let steps = axis_steps(width as f32, chars);
                assert!(
                    (steps + 1) as f32 * label <= width as f32,
                    "{chars} at {width}"
                );
                assert!(steps >= last, "a wider axis keeps its labels");
                last = steps;
            }
            assert_eq!(last, 4);
        }
    }
}
