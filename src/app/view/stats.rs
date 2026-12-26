//! The Stats tab: what was listened to over a period chosen at its top,
//! ranked by the time heard, and the period's recap ("Rewind"), with the
//! recap to copy or share and the whole history to export.

use std::sync::Arc;

use chrono::{Datelike, NaiveDate, Weekday};
use nsh_base::theme;
use nsh_core::prelude::*;

use super::format::total_duration;
use crate::app::store::{store, Store};
use crate::app::Message;
use crate::library::{Bar, Entry, Period, Report};
use crate::theme::{self as tokens, CHROME_BORDER_WIDTH};
use crate::ui::{self, caption, hint, scroll, section_title, strip, warning_strip, ROW_HEIGHT};

/// A figure of the summary: at least this wide, inset 12 across and 10
/// down; its value 18pt semibold over an 11pt name and a 10pt note.
const TILE_MIN_WIDTH: f32 = 150.0;
const TILE_PADDING_X: f32 = 12.0;
const TILE_PADDING_Y: f32 = 10.0;
const TILE_GAP: f32 = 3.0;
const TILE_VALUE_SIZE: f32 = 18.0;
const TILE_NAME_SIZE: f32 = 10.0;
const TILE_NOTE_SIZE: f32 = 10.0;
const TILE_LETTER_SPACING: f32 = 0.6;
/// A chart: its bars this tall at most, 2 apart, over 16 of labels; inset
/// 12 across and 10 down.
const CHART_HEIGHT: f32 = 120.0;
const SMALL_CHART_HEIGHT: f32 = 72.0;
const CHART_PADDING_X: f32 = 12.0;
const CHART_PADDING_Y: f32 = 10.0;
const BAR_GAP: f32 = 2.0;
const BAR_MIN_HEIGHT: f32 = 2.0;
const CHART_LABEL_HEIGHT: f32 = 16.0;
const CHART_LABEL_SIZE: f32 = 9.0;
/// The most labels a chart writes under its bars; the rest are left out.
const CHART_LABELS: usize = 8;
/// A small chart beside another: at least this wide.
const SMALL_CHART_MIN_WIDTH: f32 = 260.0;
/// The bars that are not the highest: 45% of the accent.
const BAR_TINT: f32 = 0.45;
/// A line of a list or of the recap: 28 and its bottom line.
const LINE_HEIGHT: f32 = 29.0;
const LINE_TEXT_SIZE: f32 = 11.0;
const LINE_PADDING_X: f32 = 10.0;
/// A ranked line: its rank, then its name over who made it, then a share
/// bar and the time.
const RANKED_HEIGHT: f32 = 41.0;
const RANK_WIDTH: f32 = 28.0;
const DETAIL_TEXT_SIZE: f32 = 10.0;
const SHARE_WIDTH: f32 = 64.0;
const SHARE_HEIGHT: f32 = 3.0;
const TIME_WIDTH: f32 = 92.0;
/// The recap's label column.
const LABEL_WIDTH: f32 = 116.0;

/// The Stats tab: the periods to choose from, what came of an export,
/// then the stats of the chosen period.
pub(super) fn stats() -> impl IntoElement {
    let store = store();
    let period = store.select(|model| model.stats.period());
    let report = store.select(|model| model.stats.report().cloned());
    let exported = store.select(|model| model.stats.exported.clone());
    let border = move || theme().border;

    view()
        .flex_1()
        .min_h(px(0.0))
        .child(periods(store, period))
        .child(dynamic(move || match exported.get() {
            None => view().into_element(),
            Some(Ok(path)) => export_done(path).into_element(),
            Some(Err(error)) => {
                warning_strip(format!("The history could not be exported: {error}"))
                    .border_b_1()
                    .border_color(border)
                    .into_element()
            }
        }))
        // The scroll outlives the stats in it: new ones, as listening goes
        // on, leave it where it was.
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .child(dynamic(move || match report.get() {
                    None => strip("Working out your listening stats…")
                        .border_b_1()
                        .border_color(border)
                        .into_element(),
                    Some(report) if report.listens == 0 && report.listened_ms == 0 => {
                        nothing_heard(&report).into_element()
                    }
                    Some(report) => body(store, report).into_element(),
                })),
        )
}

/// A row of cells, one a period, the chosen one in the accent.
fn periods(store: Store, chosen: Memo<Period>) -> View {
    let border = move || theme().border;
    view()
        .w_full()
        .h(px(ROW_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .children(
            Period::ALL
                .into_iter()
                .enumerate()
                .map(move |(index, period)| {
                    let cell = ui::choice(
                        period.label(),
                        move || chosen.get() == period,
                        move || store.dispatch(Message::StatsPeriodChosen(period)),
                    );
                    if index == 0 {
                        cell
                    } else {
                        cell.border_l_1().border_color(border)
                    }
                }),
        )
}

/// Where the history went, and a cell that shows it in its folder.
fn export_done(path: std::path::PathBuf) -> View {
    let border = move || theme().border;
    let said = format!("Listening history saved to {}", path.display());
    view()
        .w_full()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .border_b_1()
        .border_color(border)
        .child(view().flex_1().min_w(px(0.0)).child(strip(said)))
        .child(
            ui::button("Show in folder", move || {
                let revealed = reveal_path(path.clone());
                spawn(async move {
                    if let Err(error) = revealed.await {
                        eprintln!("Showing the export failed: {error}");
                    }
                });
            })
            .border_l_1()
            .border_color(border),
        )
}

/// A period with nothing heard in it: what fills the tab once there is,
/// and the export, which holds the rest of the history.
fn nothing_heard(report: &Report) -> View {
    let border = move || theme().border;
    let said = match report.period {
        Period::AllTime => "Nothing has been listened to yet. Play something: what you hear \
                            is counted here, by the time you spend on it."
            .to_owned(),
        period => format!(
            "Nothing was listened to in the last {}. Choose a longer period, or play something.",
            period.label().to_lowercase()
        ),
    };
    view()
        .w_full()
        .child(strip(said).border_b_1().border_color(border))
}

/// The summary, the charts, the recap, the rankings, the months and what
/// was skipped, in one column; the actions at its end.
fn body(store: Store, report: Arc<Report>) -> View {
    let mut column = view()
        .w_full()
        .selectable(true)
        .child(summary(&report))
        .child(section_title("Listening time"))
        .child(chart(&report.timeline, CHART_HEIGHT))
        .child(rhythm(&report))
        .child(section_title("Rewind"))
        .children(
            recap(&report)
                .into_iter()
                .map(|(name, value)| line(name, value)),
        )
        .child(ranked_section(
            "Top artists",
            &report.top_artists,
            report.listened_ms,
            None,
        ))
        .child(ranked_section(
            "Top albums",
            &report.top_albums,
            report.listened_ms,
            None,
        ))
        .child(ranked_section(
            "Top tracks",
            &report.top_tracks,
            report.listened_ms,
            Some(store),
        ));
    if report.months.len() > 1 {
        column = column
            .child(section_title("Months"))
            .children(report.months.iter().map(|month| {
                let value = match (&month.top_artist, month.ms) {
                    (_, 0) => "Nothing".to_owned(),
                    (Some(artist), ms) => format!("{} · most of all {artist}", total_duration(ms)),
                    (None, ms) => total_duration(ms),
                };
                line_owned(month.label.clone(), value)
            }));
    }
    if !report.most_skipped.is_empty() {
        column =
            column
                .child(section_title("Skipped most"))
                .children(report.most_skipped.iter().map(|entry| {
                    let times = if entry.skips == 1 {
                        "once".to_owned()
                    } else {
                        format!("{} times", entry.skips)
                    };
                    line_owned(named(entry), format!("Left early {times}"))
                }));
    }
    column.child(actions(report))
}

/// The period's figures, as tiles that wrap to the width.
fn summary(report: &Report) -> View {
    let previous = report.period.previous_label();
    let average = (report.active_days > 0).then(|| {
        format!(
            "{} a day",
            total_duration(report.listened_ms / u64::from(report.active_days))
        )
    });
    let skip_share = (report.skips * 100)
        .checked_div(report.listens)
        .map(|percent| format!("{percent}% of listens"));
    let streak = format!("Longest {}", days(report.longest_streak));
    let new_artists = (report.new_artists > 0 && report.period != Period::AllTime)
        .then(|| format!("{} new", report.new_artists));

    view()
        .w_full()
        .flex_shrink_0()
        .flex_row()
        .flex_wrap()
        .border_b_1()
        .border_color(move || theme().border)
        .child(tile(
            "Listened",
            total_duration(report.listened_ms),
            change(report.listened_ms, report.previous_ms)
                .map(|change| format!("{change} on {previous}")),
        ))
        .child(tile(
            "Plays",
            report.plays.to_string(),
            change(
                u64::from(report.plays),
                report.previous_plays.map(u64::from),
            )
            .map(|change| format!("{change} on {previous}")),
        ))
        .child(tile(
            "Days listened",
            format!("{} of {}", report.active_days, report.days),
            average,
        ))
        .child(tile("Streak", days(report.current_streak), Some(streak)))
        .child(tile("Artists", report.artists.to_string(), new_artists))
        .child(tile("Tracks", report.tracks.to_string(), None))
        .child(tile("Skipped", report.skips.to_string(), skip_share))
}

/// One figure: its name, its value and, under, what it says beside.
fn tile(name: &'static str, value: String, note: Option<String>) -> View {
    let label = match &note {
        Some(note) => format!("{name}: {value}, {note}"),
        None => format!("{name}: {value}"),
    };
    view()
        .flex_1()
        .min_w(px(TILE_MIN_WIDTH))
        .px(px(TILE_PADDING_X))
        .py(px(TILE_PADDING_Y))
        .gap(px(TILE_GAP))
        .role(AccessibilityRole::Text)
        .label(label)
        .child(
            caption(name.to_uppercase(), TILE_NAME_SIZE)
                .letter_spacing(AbsoluteLength::from(px(TILE_LETTER_SPACING)))
                .text_color(move || theme().muted_foreground),
        )
        .child(
            caption(value, TILE_VALUE_SIZE)
                .tabular_nums()
                .text_color(move || theme().foreground),
        )
        .child(
            text(note.unwrap_or_default())
                .text_size(px(TILE_NOTE_SIZE))
                .number_of_lines(1)
                .text_color(tokens::text_faint),
        )
}

/// When in the day and the week the listening was: two small charts side
/// by side, one over the other when narrow.
fn rhythm(report: &Report) -> View {
    let hours: Vec<Bar> = report
        .hours
        .iter()
        .enumerate()
        .map(|(hour, &ms)| Bar {
            label: format!("{hour:02}"),
            detail: format!("{hour:02}:00–{:02}:00", (hour + 1) % 24),
            ms,
        })
        .collect();
    let weekdays: Vec<Bar> = report
        .weekdays
        .iter()
        .enumerate()
        .map(|(day, &ms)| {
            let weekday = Weekday::try_from(day as u8).unwrap_or(Weekday::Mon);
            Bar {
                label: short_weekday(weekday).to_owned(),
                detail: plural_weekday(weekday).to_owned(),
                ms,
            }
        })
        .collect();
    let half = |title: &'static str, bars: &[Bar]| {
        view()
            .flex_1()
            .min_w(px(SMALL_CHART_MIN_WIDTH))
            .child(section_title(title))
            .child(chart(bars, SMALL_CHART_HEIGHT))
    };
    view()
        .w_full()
        .flex_shrink_0()
        .flex_row()
        .flex_wrap()
        .child(half("Time of day", &hours))
        .child(half("Days of the week", &weekdays))
}

/// Bars of `bars`, the highest `height` tall and in the accent, the rest
/// a tint of it; a few labels under them, and the whole of each in a
/// tooltip.
fn chart(bars: &[Bar], height: f32) -> View {
    let highest = bars.iter().map(|bar| bar.ms).max().unwrap_or(0);
    let every = bars.len().div_ceil(CHART_LABELS).max(1);
    let columns = bars.iter().map(|bar| {
        let fraction = if highest == 0 {
            0.0
        } else {
            bar.ms as f32 / highest as f32
        };
        let peak = highest > 0 && bar.ms == highest;
        let said = format!("{}: {}", bar.detail, heard(bar.ms));
        view()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .justify_end()
            .tooltip(hint(said.clone()))
            .role(AccessibilityRole::Text)
            .label(said)
            .child(
                view()
                    .w_full()
                    .h(relative(fraction))
                    .min_h(px(if bar.ms > 0 { BAR_MIN_HEIGHT } else { 0.0 }))
                    .rounded_sm()
                    .bg(move || {
                        if peak {
                            theme().primary
                        } else {
                            theme().primary.opacity(BAR_TINT)
                        }
                    }),
            )
    });
    let labels = bars.iter().enumerate().map(|(index, bar)| {
        let shown = index % every == 0;
        view().flex_1().min_w(px(0.0)).items_center().child(
            text(if shown {
                bar.label.clone()
            } else {
                String::new()
            })
            .text_size(px(CHART_LABEL_SIZE))
            .number_of_lines(1)
            .tabular_nums()
            .text_color(move || theme().muted_foreground),
        )
    });

    view()
        .w_full()
        .flex_shrink_0()
        .px(px(CHART_PADDING_X))
        .pt(px(CHART_PADDING_Y))
        .pb(px(CHART_PADDING_Y / 2.0))
        .border_b_1()
        .border_color(move || theme().border)
        .child(
            view()
                .w_full()
                .h(px(height))
                .flex_row()
                .items_end()
                .gap(px(BAR_GAP))
                .border_b_1()
                .border_color(move || theme().border)
                .children(columns),
        )
        .child(
            view()
                .w_full()
                .h(px(CHART_LABEL_HEIGHT))
                .flex_row()
                .items_center()
                .gap(px(BAR_GAP))
                .children(labels),
        )
}

/// The recap of the period, a line each: what it was most, and when.
fn recap(report: &Report) -> Vec<(&'static str, String)> {
    let mut lines = Vec::new();
    if let (Some(top), Some(share)) = (report.top_artists.first(), report.top_artist_share) {
        lines.push((
            "Top artist",
            format!("{} · {share}% of your listening", top.name),
        ));
    }
    if let Some(track) = report.top_tracks.first() {
        lines.push((
            "Top track",
            format!("{} · {}", named(track), heard(track.ms)),
        ));
    }
    if let Some(album) = report.top_albums.first() {
        lines.push(("Top album", named(album)));
    }
    if report.months.len() > 1
        && let Some(month) = report.biggest_month()
    {
        lines.push((
            "Biggest month",
            format!("{} · {}", month.label, heard(month.ms)),
        ));
    }
    if let Some((day, ms)) = report.peak_day {
        lines.push(("Biggest day", format!("{} · {}", long_date(day), heard(ms))));
    }
    if let Some(weekday) = report.favourite_weekday {
        lines.push(("Favourite day", plural_weekday(weekday).to_owned()));
    }
    if let Some(hour) = report.peak_hour {
        lines.push((
            "Favourite hour",
            format!("{hour:02}:00–{:02}:00", (hour + 1) % 24),
        ));
    }
    if report.longest_streak > 1 {
        lines.push((
            "Longest streak",
            format!("{} in a row", days(report.longest_streak)),
        ));
    }
    if let Some((artist, on)) = &report.loyal_artist
        && *on > 1
    {
        lines.push(("Most loyal to", format!("{artist} · on {}", days(*on))));
    }
    if let Some((entry, at)) = &report.first_play {
        lines.push((
            "First play",
            format!(
                "{} · {} at {}",
                named(entry),
                long_date(at.date()),
                at.format("%H:%M")
            ),
        ));
    }
    if let Some((entry, day, times)) = &report.most_repeated {
        lines.push((
            "On repeat",
            format!("{} · {times} times on {}", named(entry), long_date(*day)),
        ));
    }
    if report.new_artists > 0 && report.period != Period::AllTime {
        let mut names = report.new_artist_names.join(", ");
        let unnamed = report.new_artists as usize - report.new_artist_names.len();
        if unnamed > 0 {
            names.push_str(&format!(" and {unnamed} more"));
        }
        lines.push(("New artists", names));
    }
    lines
}

/// A line of the recap or of a list: its name in the label column, its
/// value after it.
fn line(name: &'static str, value: String) -> View {
    line_owned(name.to_owned(), value)
}

fn line_owned(name: String, value: String) -> View {
    let border = move || theme().border;
    view()
        .h(px(LINE_HEIGHT))
        .w_full()
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .role(AccessibilityRole::Text)
        .label(format!("{name}: {value}"))
        .child(
            view()
                .w(px(LABEL_WIDTH))
                .h_full()
                .flex_shrink_0()
                .justify_center()
                .px(px(LINE_PADDING_X))
                .tooltip(hint(name.clone()))
                .child(
                    text(name)
                        .text_size(px(LINE_TEXT_SIZE))
                        .number_of_lines(1)
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .justify_center()
                .px(px(LINE_PADDING_X))
                .border_l_1()
                .border_color(border)
                .tooltip(hint(value.clone()))
                .child(
                    text(value)
                        .text_size(px(LINE_TEXT_SIZE))
                        .number_of_lines(1)
                        .tabular_nums()
                        .text_color(move || theme().foreground),
                ),
        )
}

/// A ranking under its title; its lines play their track when pressed,
/// given the `store` to play with.
fn ranked_section(
    title: &'static str,
    entries: &[Entry],
    total_ms: u64,
    store: Option<Store>,
) -> View {
    if entries.is_empty() {
        return view();
    }
    let highest = entries.first().map_or(1, |entry| entry.ms.max(1));
    view()
        .w_full()
        .flex_shrink_0()
        .child(section_title(title))
        .children(
            entries
                .iter()
                .enumerate()
                .map(|(index, entry)| ranked(index + 1, entry, highest, total_ms, store)),
        )
}

/// A ranked line: its rank, its name over who made it, a bar of its time
/// against the first's, and the time and plays.
fn ranked(
    rank: usize,
    entry: &Entry,
    highest: u64,
    total_ms: u64,
    store: Option<Store>,
) -> AnyElement {
    let border = move || theme().border;
    let fraction = entry.ms as f32 / highest as f32;
    let share = (entry.ms * 100).checked_div(total_ms).unwrap_or(0);
    let plays = match entry.plays {
        1 => "1 play".to_owned(),
        plays => format!("{plays} plays"),
    };
    let said = format!(
        "{rank}. {}: {}, {plays}, {share}% of the time listened",
        named(entry),
        heard(entry.ms)
    );
    let name = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .justify_center()
        .gap(px(1.0))
        .px(px(LINE_PADDING_X))
        .tooltip(hint(named(entry)))
        .child(
            text(entry.name.clone())
                .text_size(px(LINE_TEXT_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .number_of_lines(1)
                .text_color(move || theme().foreground),
        )
        .when_some(entry.detail.clone(), |name, detail| {
            name.child(
                text(detail)
                    .text_size(px(DETAIL_TEXT_SIZE))
                    .number_of_lines(1)
                    .text_color(move || theme().muted_foreground),
            )
        });
    let bar = view()
        .w(px(SHARE_WIDTH))
        .h(px(SHARE_HEIGHT))
        .flex_shrink_0()
        .rounded_sm()
        .bg(move || theme().border)
        .child(
            view()
                .h_full()
                .w(relative(fraction))
                .rounded_sm()
                .bg(move || theme().primary),
        );
    let time = view()
        .w(px(TIME_WIDTH))
        .h_full()
        .flex_shrink_0()
        .justify_center()
        .items_end()
        .px(px(LINE_PADDING_X))
        .gap(px(1.0))
        .child(
            text(heard(entry.ms))
                .text_size(px(LINE_TEXT_SIZE))
                .number_of_lines(1)
                .tabular_nums()
                .text_color(move || theme().foreground),
        )
        .child(
            text(plays)
                .text_size(px(DETAIL_TEXT_SIZE))
                .number_of_lines(1)
                .tabular_nums()
                .text_color(move || theme().muted_foreground),
        );
    let rank = view()
        .w(px(RANK_WIDTH))
        .h_full()
        .flex_shrink_0()
        .items_end()
        .justify_center()
        .child(
            text(rank.to_string())
                .text_size(px(LINE_TEXT_SIZE))
                .tabular_nums()
                .text_color(tokens::text_faint),
        );

    let content = |line: View| {
        line.h(px(RANKED_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .border_b_1()
            .border_color(border)
            .child(rank)
            .child(name)
            .child(bar)
            .child(time)
    };
    match (store, entry.track_id) {
        (Some(store), Some(track_id)) => nsh_base::button()
            .w_full()
            .transition_colors()
            .hover(|s| s.bg(move || theme().card))
            .active(|s| s.bg(move || theme().border))
            .focus_visible(|s| s.outline(px(1.0)).outline_color(move || theme().ring))
            .accessibility_label(format!("Play {said}"))
            .on_press(move || store.dispatch(Message::StatsTrackPressed(track_id)))
            .child(content(view()))
            .into_element(),
        _ => content(view().role(AccessibilityRole::Text).label(said)).into_element(),
    }
}

/// The recap to take away: copied, or shared where the system shares;
/// and the whole history, exported as CSV.
fn actions(report: Arc<Report>) -> View {
    let store = store();
    let border = move || theme().border;
    let copied = signal(false);
    // The recap is put into words when it is taken, not whenever the
    // stats are drawn.
    let shared = Arc::clone(&report);
    let row = view()
        .w_full()
        .h(px(ROW_HEIGHT + CHROME_BORDER_WIDTH))
        .flex_shrink_0()
        .flex_row()
        .border_b_1()
        .border_color(border)
        .child(ui::button("Copy recap", move || {
            let written = set_clipboard_text(recap_text(&report));
            spawn(async move {
                if !matches!(written.await, nsh_core::element::ClipboardWrite::Failed) {
                    copied.set(true);
                }
            });
        }))
        .child(
            ui::button("Export history (CSV)", move || {
                store.dispatch(Message::ExportListensPressed)
            })
            .border_l_1()
            .border_r_1()
            .border_color(border),
        );
    #[cfg(target_os = "android")]
    let row = row.child(
        ui::button("Share recap", move || {
            let request = nsh_extra::share::ShareRequest::new()
                .title("My listening on 618 Player")
                .text(recap_text(&shared));
            spawn(async move {
                if let Err(error) = nsh_extra::share::show(request).await {
                    log::warn!("Sharing the recap failed: {error:?}");
                }
            });
        })
        .border_r_1()
        .border_color(border),
    );
    #[cfg(not(target_os = "android"))]
    let _ = shared;

    view()
        .w_full()
        .flex_shrink_0()
        .child(section_title("Take it with you"))
        .child(row)
        .child(when(
            move || copied.get(),
            move || {
                strip("The recap is on the clipboard.")
                    .border_b_1()
                    .border_color(border)
                    .into_element()
            },
        ))
        .child(
            strip(
                "Listening is counted by the time each track plays: pauses and \
                 skipped-over parts add nothing. It stays on this device, unless you \
                 send it to another of yours with Sync. The export holds every \
                 listen, with when and how it ended.",
            )
            .border_b_1()
            .border_color(border),
        )
}

/// The recap as text, to paste or send.
fn recap_text(report: &Report) -> String {
    let mut text = format!(
        "My listening, {} ({} – {})\n{} listened",
        report.period.label().to_lowercase(),
        long_date(report.from),
        long_date(report.to),
        total_duration(report.listened_ms),
    );
    if let Some(change) = change(report.listened_ms, report.previous_ms) {
        text.push_str(&format!(
            " ({change} on {})",
            report.period.previous_label()
        ));
    }
    text.push_str(&format!(
        " · {} plays · {} of {} days\n",
        report.plays, report.active_days, report.days
    ));
    let list = |title: &str, entries: &[Entry], top: usize| -> String {
        if entries.is_empty() {
            return String::new();
        }
        let names: Vec<String> = entries
            .iter()
            .take(top)
            .enumerate()
            .map(|(index, entry)| format!("{}. {}", index + 1, named(entry)))
            .collect();
        format!("\n{title}\n{}\n", names.join("\n"))
    };
    text.push_str(&list("Top artists", &report.top_artists, 5));
    text.push_str(&list("Top tracks", &report.top_tracks, 5));
    text.push_str(&list("Top albums", &report.top_albums, 5));
    let highlights = recap(report);
    if !highlights.is_empty() {
        text.push('\n');
        for (name, value) in highlights {
            text.push_str(&format!("{name}: {value}\n"));
        }
    }
    text.push_str("\n— 618 Player");
    text
}

/// "+23%", "−8%", or "new" when there was nothing before; none when there
/// is nothing to compare with.
fn change(now: u64, before: Option<u64>) -> Option<String> {
    let before = before?;
    if before == 0 {
        return (now > 0).then(|| "new".to_owned());
    }
    let percent = ((now as f64 / before as f64 - 1.0) * 100.0).round() as i64;
    Some(match percent {
        0 => "same as".to_owned(),
        percent if percent > 0 => format!("+{percent}%"),
        percent => format!("−{}%", percent.unsigned_abs()),
    })
}

/// A length of time heard, never "0 sec" for a little.
fn heard(ms: u64) -> String {
    if ms > 0 && ms < 1_000 {
        "under a second".to_owned()
    } else {
        total_duration(ms)
    }
}

fn days(count: u32) -> String {
    match count {
        1 => "1 day".to_owned(),
        count => format!("{count} days"),
    }
}

/// A track or an album with who made it: "Title — Artist".
fn named(entry: &Entry) -> String {
    match &entry.detail {
        Some(detail) => format!("{} — {detail}", entry.name),
        None => entry.name.clone(),
    }
}

/// "Thursday 13 June", with the year when it is not this one's.
fn long_date(day: NaiveDate) -> String {
    let this_year = chrono::Local::now().year();
    if day.year() == this_year {
        day.format("%A %-d %B").to_string()
    } else {
        day.format("%A %-d %B %Y").to_string()
    }
}

fn short_weekday(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "Mon",
        Weekday::Tue => "Tue",
        Weekday::Wed => "Wed",
        Weekday::Thu => "Thu",
        Weekday::Fri => "Fri",
        Weekday::Sat => "Sat",
        Weekday::Sun => "Sun",
    }
}

fn plural_weekday(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "Mondays",
        Weekday::Tue => "Tuesdays",
        Weekday::Wed => "Wednesdays",
        Weekday::Thu => "Thursdays",
        Weekday::Fri => "Fridays",
        Weekday::Sat => "Saturdays",
        Weekday::Sun => "Sundays",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_read_as_people_say_them() {
        assert_eq!(change(10, None), None);
        assert_eq!(change(0, Some(0)), None);
        assert_eq!(change(5, Some(0)).as_deref(), Some("new"));
        assert_eq!(change(123, Some(100)).as_deref(), Some("+23%"));
        assert_eq!(change(92, Some(100)).as_deref(), Some("−8%"));
        assert_eq!(heard(400), "under a second");
        assert_eq!(days(1), "1 day");
    }

    #[test]
    fn the_recap_names_the_period_its_tops_and_highlights() {
        let entry = |name: &str, detail: Option<&str>, ms| Entry {
            name: name.to_owned(),
            detail: detail.map(str::to_owned),
            ms,
            plays: 2,
            skips: 0,
            track_id: Some(1),
        };
        let report = Report {
            period: Period::Week,
            from: NaiveDate::from_ymd_opt(2020, 6, 9).unwrap(),
            to: NaiveDate::from_ymd_opt(2020, 6, 15).unwrap(),
            listened_ms: 3_600_000,
            previous_ms: Some(1_800_000),
            plays: 12,
            active_days: 3,
            days: 7,
            top_artists: vec![entry("Bo", None, 2_400_000)],
            top_tracks: vec![entry("Gamma", Some("Bo"), 2_400_000)],
            top_artist_share: Some(66),
            longest_streak: 3,
            ..Report::default()
        };
        let text = recap_text(&report);
        assert!(text.starts_with(
            "My listening, 7 days (Tuesday 9 June 2020 – Monday 15 June 2020)\n\
             1 hr listened (+100% on the 7 days before) · 12 plays · 3 of 7 days\n"
        ));
        assert!(text.contains("\nTop tracks\n1. Gamma — Bo\n"));
        assert!(text.contains("Top artist: Bo · 66% of your listening\n"));
        assert!(text.contains("Longest streak: 3 days in a row\n"));
    }
}
