//! The number, time, and title formats the pages use, and the few places
//! where a page puts stock parts together.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    App, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::group_box::{GroupBox, GroupBoxVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use jiff::{Timestamp, tz::TimeZone};

use crate::scan::Session;

/// Series colors from the theme, in a fixed order so a name keeps its color.
pub(crate) fn series(index: usize, cx: &App) -> Hsla {
    let theme = cx.theme();
    let hues = [
        theme.primary,
        theme.blue,
        theme.green,
        theme.yellow,
        theme.red,
        theme.cyan,
        theme.magenta,
        theme.muted_foreground,
    ];
    hues[index % hues.len()]
}

/// The mark drawn before a session's title: the agent's own logo where ns-ui
/// has one, else Lucide's bot.
pub(crate) fn agent_icon(source: &str) -> Icon {
    let mark = match source {
        "grok" => "agent-grok",
        "kiro-ide" => "agent-kiro",
        "kiro-cli" => "agent-kiro-cli",
        "omp" => "agent-omp",
        "pi" => "agent-pi",
        "devin" => "agent-devin",
        "dsh" => "agent-dsh",
        "qoder-cli" | "qoder-ide" => "agent-qoder",
        _ => return Icon::new(IconName::Bot),
    };
    Icon::default().path(format!("icons/{mark}.svg"))
}

/// A stock tooltip on any element.
pub(crate) fn tip(
    id: impl Into<gpui::ElementId>,
    text: impl Into<SharedString>,
    child: impl IntoElement,
) -> impl IntoElement {
    let text = text.into();
    div()
        .id(id)
        .child(child)
        .tooltip(move |window: &mut Window, cx: &mut App| {
            Tooltip::new(text.clone()).build(window, cx)
        })
}

/// `13260610` as `13,260,610`.
pub(crate) fn grouped(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (position, digit) in digits.chars().enumerate() {
        if position > 0 && (digits.len() - position).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    if value < 0 {
        out.insert(0, '-');
    }
    out
}

/// `1 session`, `76 sessions`.
pub(crate) fn plural(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun}")
    } else {
        format!("{} {noun}s", grouped(count as i64))
    }
}

/// Estimated tokens for a byte size, in the compact form: `850`, `206.7k`, `13.3M`.
/// The estimate is the report's own: four bytes per token.
pub(crate) fn tokens(bytes: i64) -> String {
    crate::count((bytes / 4) as f64)
}

/// The exact figure behind a compact token count, for a tooltip.
pub(crate) fn exact_tokens(bytes: i64) -> String {
    format!(
        "{} est. tokens ({} bytes ÷ 4)",
        grouped(bytes / 4),
        grouped(bytes)
    )
}

/// `Oct 15 16:36 2026` in the local zone.
pub(crate) fn when(seconds: f64) -> String {
    Timestamp::from_second(seconds as i64)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned(TimeZone::system())
        .strftime("%a %b %d %Y, %H:%M")
        .to_string()
}

/// Last-active time as a person says it: `5m ago`, `3h ago`, `12d ago`.
pub(crate) fn ago(seconds: f64) -> String {
    if seconds <= 0.0 {
        return "unknown time".into();
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(seconds);
    let delta = (now - seconds).max(0.0);
    if delta < 60.0 {
        "just now".into()
    } else if delta < 3_600.0 {
        format!("{}m ago", (delta / 60.0) as i64)
    } else if delta < 86_400.0 {
        format!("{}h ago", (delta / 3_600.0) as i64)
    } else if delta < 30.0 * 86_400.0 {
        format!("{}d ago", (delta / 86_400.0) as i64)
    } else {
        Timestamp::from_second(seconds as i64)
            .unwrap_or(Timestamp::UNIX_EPOCH)
            .to_zoned(TimeZone::system())
            .strftime("%b %d, %Y")
            .to_string()
    }
}

/// `text` cut to `max` characters with an ellipsis.
pub(crate) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let head: String = text.chars().take(max.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

fn is_uuid(text: &str) -> bool {
    text.len() >= 30 && text.chars().all(|ch| ch.is_ascii_hexdigit() || ch == '-')
}

/// A title the scanner made up because the log has none: `Untitled`, a bare
/// id, or `session-<id>`.
pub(crate) fn placeholder(title: &str) -> bool {
    let title = title.trim();
    title.is_empty()
        || title == "Untitled"
        || is_uuid(title)
        || title.strip_prefix("session-").is_some_and(is_uuid)
}

/// Text without the markup an agent leaves in a title: leading emoji, `#`
/// headings, `>` quotes, `- ` bullets, and `**` / backtick emphasis.
pub(crate) fn plain(text: &str) -> String {
    let mut text = text.replace("**", "").replace('`', "");
    loop {
        let trimmed = text.trim_start();
        let stripped = trimmed
            .strip_prefix(['#', '>', '*'])
            .or_else(|| trimmed.strip_prefix("- "))
            .or_else(|| trimmed.strip_prefix(|ch: char| !ch.is_ascii() && !ch.is_alphanumeric()));
        match stripped {
            Some(rest) => text = rest.to_string(),
            None => return trimmed.trim_end().to_string(),
        }
    }
}

/// What a list row calls a session, and whether to dim it (no real title).
pub(crate) fn display_title(session: &Session) -> (String, bool) {
    if placeholder(&session.title) {
        let id = session.id.split(':').next_back().unwrap_or(&session.id);
        let id: String = id.trim_start_matches("session-").chars().take(8).collect();
        return (format!("Untitled session · {id}"), true);
    }
    let cleaned = plain(&session.title);
    if cleaned.is_empty() {
        (session.title.trim().to_string(), false)
    } else {
        (cleaned, false)
    }
}

/// The folder name of each workspace path and, where two share a name, the
/// shortest run of parent folders that tells them apart (`gnasdev/` for
/// `~/Github/gnasdev/infra`). A temporary path says `tmp/` instead when that
/// is enough. Returns `(name, parent_hint)` per input, in order; the hint ends
/// in `/` or is empty.
pub(crate) fn workspace_labels(paths: &[String]) -> Vec<(String, String)> {
    let parts: Vec<Vec<&str>> = paths
        .iter()
        .map(|path| path.split('/').filter(|part| !part.is_empty()).collect())
        .collect();
    let name = |at: usize| -> String {
        if paths[at].is_empty() {
            "(no workspace)".to_string()
        } else {
            parts[at].last().copied().unwrap_or("/").to_string()
        }
    };
    let hint = |at: usize, depth: usize| -> String {
        let folders = &parts[at];
        let count = folders.len().saturating_sub(1).min(depth);
        if count == 0 {
            return String::new();
        }
        format!(
            "{}/",
            folders[folders.len() - 1 - count..folders.len() - 1].join("/")
        )
    };
    let mut out: Vec<(String, String)> = (0..paths.len())
        .map(|at| (name(at), String::new()))
        .collect();
    let mut groups: std::collections::HashMap<String, Vec<usize>> =
        std::collections::HashMap::new();
    for (at, (label, _)) in out.iter().enumerate() {
        groups.entry(label.to_lowercase()).or_default().push(at);
    }
    for members in groups.values().filter(|members| members.len() > 1) {
        // Prefer `tmp/` for temporary paths when it keeps the group distinct.
        let tagged: Vec<String> = members
            .iter()
            .map(|&at| {
                if crate::scan::is_temporary(&paths[at]) {
                    "tmp/".to_string()
                } else {
                    String::new()
                }
            })
            .collect();
        for depth in 1..=members.iter().map(|&at| parts[at].len()).max().unwrap_or(1) {
            let hints: Vec<String> = members
                .iter()
                .zip(&tagged)
                .map(|(&at, tag)| {
                    if tag.is_empty() {
                        hint(at, depth)
                    } else {
                        tag.clone()
                    }
                })
                .collect();
            let unique = hints.iter().enumerate().all(|(i, h)| {
                hints
                    .iter()
                    .enumerate()
                    .all(|(j, other)| i == j || h != other)
            });
            if unique || depth == members.iter().map(|&at| parts[at].len()).max().unwrap_or(1) {
                for (&at, h) in members.iter().zip(hints) {
                    out[at].1 = h;
                }
                break;
            }
        }
    }
    out
}

/// A model id without its provider prefix: `kiro/gpt-5-6-luna` is `gpt-5-6-luna`.
pub(crate) fn short_model(model: &str) -> &str {
    model.rsplit('/').next().unwrap_or(model)
}

/// The second line of a list row: when, how big, which model.
pub(crate) fn row_meta(session: &Session) -> String {
    let mut parts = vec![
        ago(session.updated),
        format!("{} tokens", tokens(session.bytes as i64)),
    ];
    if !session.model.is_empty() {
        parts.push(short_model(&session.model).to_string());
    }
    parts.join(" · ")
}

/// A section heading: one style for every page.
pub(crate) fn heading(text: impl Into<SharedString>) -> Div {
    div().mt_2().text_base().font_semibold().child(text.into())
}

/// Explanatory text under a heading.
pub(crate) fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// One number with its label. `exact` is the unrounded figure for a tooltip.
pub(crate) fn stat_card(
    id: &'static str,
    label: &str,
    value: String,
    caption: &str,
    exact: Option<String>,
    cx: &App,
) -> impl IntoElement {
    let card = GroupBox::new()
        .outline()
        .title(SharedString::from(label.to_string()))
        .child(div().text_2xl().font_semibold().child(value))
        .child(note(caption.to_string(), cx));
    // The hint wraps the card inside the flex cell, so every cell grows alike.
    let cell = div().flex_1().min_w_40();
    match exact {
        Some(exact) => cell.child(tip(id, exact, card)),
        None => cell.child(card),
    }
}

/// Numbers on one wrapping line: a bold value then its label.
pub(crate) fn stat_line(items: Vec<(String, String)>, cx: &App) -> Div {
    h_flex()
        .w_full()
        .flex_wrap()
        .gap_x_4()
        .gap_y_1()
        .text_sm()
        .children(items.into_iter().map(|(value, label)| {
            h_flex()
                .gap_1()
                .child(div().font_semibold().child(value))
                .child(div().text_color(cx.theme().muted_foreground).child(label))
        }))
}

/// Ranked parts of a whole: for each, its name, amount, share, and a bar.
/// Shows the first `top` parts and folds the rest into `+k more`. `exact`
/// writes the tooltip for a part.
pub(crate) fn breakdown(
    id: &'static str,
    rows: &[(String, i64)],
    top: usize,
    show: fn(i64) -> String,
    exact: fn(i64) -> String,
    cx: &App,
) -> Div {
    let rows: Vec<&(String, i64)> = rows.iter().filter(|(_, value)| *value > 0).collect();
    let total: i64 = rows.iter().map(|(_, value)| *value).sum();
    if total <= 0 {
        return div();
    }
    let mut parts: Vec<(String, i64)> = rows.iter().take(top).map(|row| (*row).clone()).collect();
    if rows.len() > top {
        let rest: i64 = rows.iter().skip(top).map(|(_, value)| *value).sum();
        parts.push((format!("+{} more", rows.len() - top), rest));
    }
    v_flex()
        .w_full()
        .gap_2()
        .children(parts.into_iter().enumerate().map(|(index, (name, value))| {
            let share = value as f64 / total as f64 * 100.0;
            let shown = if share < 0.1 {
                "<0.1%".to_string()
            } else {
                format!("{share:.1}%")
            };
            let row = v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                        .child(div().flex_shrink_0().child(show(value)))
                        .child(
                            div()
                                .flex_shrink_0()
                                .min_w_12()
                                .whitespace_nowrap()
                                .text_right()
                                .text_color(cx.theme().muted_foreground)
                                .child(shown),
                        ),
                )
                .child(
                    Progress::new(SharedString::from(format!("{id}-bar-{index}")))
                        .color(series(index, cx))
                        .value(share as f32)
                        .accessibility_label(SharedString::from(format!("{name} share"))),
                );
            tip(
                SharedString::from(format!("{id}-{index}")),
                format!("{name}: {}", exact(value)),
                row,
            )
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_group_and_pluralize() {
        assert_eq!(grouped(13_260_610), "13,260,610");
        assert_eq!(grouped(-1_200), "-1,200");
        assert_eq!(plural(1, "turn"), "1 turn");
        assert_eq!(plural(0, "turn"), "0 turns");
        assert_eq!(plural(3_007, "session"), "3,007 sessions");
    }

    #[test]
    fn placeholder_titles_are_recognised() {
        assert!(placeholder("Untitled"));
        assert!(placeholder("session-d819b5b0-c0f9-4fe8-861a-0123456789ab"));
        assert!(placeholder("01a0ecac-03f9-7053-b494-57008986990c"));
        assert!(!placeholder("Fix the sidebar"));
        assert!(!placeholder("abcdef"));
    }

    #[test]
    fn duplicate_workspace_names_get_the_shortest_distinguishing_parent() {
        let paths: Vec<String> = [
            "/Users/me/Github/gnasdev/infra",
            "/Users/me/Github/infra",
            "/private/tmp/infra",
            "/Users/me/Github/ngosangns/hearth",
            "/Users/me/Github/ryan/synca",
            "/Users/me/Github/other/synca",
        ]
        .iter()
        .map(|path| path.to_string())
        .collect();
        let labels = workspace_labels(&paths);
        assert_eq!(labels[0], ("infra".into(), "gnasdev/".into()));
        assert_eq!(labels[1], ("infra".into(), "Github/".into()));
        assert_eq!(labels[2], ("infra".into(), "tmp/".into()));
        assert_eq!(labels[3], ("hearth".into(), String::new()));
        assert_eq!(labels[4], ("synca".into(), "ryan/".into()));
        assert_eq!(labels[5], ("synca".into(), "other/".into()));
        assert_eq!(workspace_labels(&["".to_string()])[0].0, "(no workspace)");
    }

    #[test]
    fn emoji_prefix_is_dropped_but_text_scripts_stay() {
        assert_eq!(plain("📁 TABS: Convert sidebar"), "TABS: Convert sidebar");
        assert_eq!(plain("Önce üç uygulama"), "Önce üç uygulama");
        assert_eq!(plain("Sửa app theo ../synca"), "Sửa app theo ../synca");
        assert_eq!(
            plain("# Task: make **date** pickers"),
            "Task: make date pickers"
        );
        assert_eq!(plain("## `fix` it"), "fix it");
        assert_eq!(plain("- review the app"), "review the app");
        assert_eq!(short_model("kiro/gpt-5-6-luna"), "gpt-5-6-luna");
    }
}
