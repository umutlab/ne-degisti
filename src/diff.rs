//! Line and word level comparison of two documents.
use crate::layout::wrap;
use similar::{Algorithm, ChangeTag, DiffTag, TextDiff, capture_diff_slices_deadline};
use std::cmp::Ordering;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Same,
    Added,
    Removed,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub text: String,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// 1-based page number.
    pub page: usize,
    pub segments: Vec<Segment>,
}

impl Cell {
    pub fn text(&self) -> String {
        self.segments.iter().map(|s| s.text.as_str()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub kind: Kind,
    pub old: Option<Cell>,
    pub new: Option<Cell>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Comparison {
    pub rows: Vec<Row>,
    pub stats: Stats,
    /// The time budget ran out, so some edits show as removed plus added.
    pub coarse: bool,
}

/// How far ahead to look for the partner of an edited line.
const PAIR_WINDOW: usize = 40;
/// Minimum share of common words for two lines to count as one edited line.
const PAIR_RATIO: f32 = 0.4;
/// Upper bound for one diff pass; past it the result is coarser but still correct.
const DEADLINE: Duration = Duration::from_secs(5);

pub const MAX_LINE_CHARS: usize = 2000;

struct Line {
    page: usize,
    text: String,
}

/// One entry per non-empty line, with runs of whitespace collapsed.
/// Very long lines are cut so that no single row is expensive to draw.
fn lines(pages: &[String]) -> Vec<Line> {
    let mut out = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        for raw in page.lines() {
            let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            if text.is_empty() {
                continue;
            }
            let page = index + 1;
            if text.len() <= MAX_LINE_CHARS {
                out.push(Line { page, text });
                continue;
            }
            let long = [Segment {
                text,
                changed: false,
            }];
            out.extend(wrap(&long, MAX_LINE_CHARS).into_iter().map(|part| {
                let text: String = part.into_iter().map(|s| s.text).collect();
                Line {
                    page,
                    text: text.trim_end().to_string(),
                }
            }));
        }
    }
    out
}

fn whole(line: &Line) -> Cell {
    Cell {
        page: line.page,
        segments: vec![Segment {
            text: line.text.clone(),
            changed: false,
        }],
    }
}

fn push(segments: &mut Vec<Segment>, text: &str, changed: bool) {
    match segments.last_mut() {
        Some(last) if last.changed == changed => last.text.push_str(text),
        _ => segments.push(Segment {
            text: text.to_string(),
            changed,
        }),
    }
}

fn sorted_words(line: &Line) -> Vec<&str> {
    let mut words: Vec<&str> = line.text.split(' ').collect();
    words.sort_unstable();
    words
}

/// How likely two lines are versions of each other, from 0 to 1. Cheap, so
/// that every candidate can be scored before the costly word diff.
fn similarity(old: &Line, old_words: &[&str], new: &Line, new_words: &[&str]) -> f32 {
    // Short lines (a price or a date in a table cell) share no words once
    // edited, so compare their characters instead.
    if old_words.len().max(new_words.len()) <= 2 {
        return TextDiff::from_chars(&old.text, &new.text).ratio();
    }
    let (mut i, mut j, mut common) = (0, 0, 0usize);
    while i < old_words.len() && j < new_words.len() {
        match old_words[i].cmp(new_words[j]) {
            Ordering::Less => i += 1,
            Ordering::Greater => j += 1,
            Ordering::Equal => {
                common += 1;
                i += 1;
                j += 1;
            }
        }
    }
    2.0 * common as f32 / (old_words.len() + new_words.len()) as f32
}

/// A `Changed` row with the differing words marked on both sides.
fn edited(old: &Line, new: &Line, deadline: Instant) -> Row {
    let diff = TextDiff::configure()
        .deadline(deadline)
        .diff_words(&old.text, &new.text);
    let (mut old_segments, mut new_segments) = (Vec::new(), Vec::new());
    for change in diff.iter_all_changes() {
        let value = change.value();
        match change.tag() {
            ChangeTag::Equal => {
                push(&mut old_segments, value, false);
                push(&mut new_segments, value, false);
            }
            ChangeTag::Delete => push(&mut old_segments, value, true),
            ChangeTag::Insert => push(&mut new_segments, value, true),
        }
    }
    Row {
        kind: Kind::Changed,
        old: Some(Cell {
            page: old.page,
            segments: old_segments,
        }),
        new: Some(Cell {
            page: new.page,
            segments: new_segments,
        }),
    }
}

fn removed(line: &Line) -> Row {
    Row {
        kind: Kind::Removed,
        old: Some(whole(line)),
        new: None,
    }
}

fn added(line: &Line) -> Row {
    Row {
        kind: Kind::Added,
        old: None,
        new: Some(whole(line)),
    }
}

/// Turns a replaced block into edited, removed and added rows, keeping order.
fn replaced(old: &[Line], new: &[Line], deadline: Instant, rows: &mut Vec<Row>) {
    let new_words: Vec<Vec<&str>> = new.iter().map(sorted_words).collect();
    let mut next_new = 0;
    for old_line in old {
        let words = sorted_words(old_line);
        let end = if Instant::now() < deadline {
            new.len().min(next_new + PAIR_WINDOW)
        } else {
            next_new
        };
        // Best match wins; a small distance penalty prefers the nearer of equals.
        let best = (next_new..end)
            .filter_map(|j| {
                let score = similarity(old_line, &words, &new[j], &new_words[j]);
                (score >= PAIR_RATIO).then_some((j, score - (j - next_new) as f32 * 0.002))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((j, _)) => {
                rows.extend(new[next_new..j].iter().map(added));
                rows.push(edited(old_line, &new[j], deadline));
                next_new = j + 1;
            }
            None => rows.push(removed(old_line)),
        }
    }
    rows.extend(new[next_new..].iter().map(added));
}

pub fn compare(old_pages: &[String], new_pages: &[String]) -> Comparison {
    let (old, new) = (lines(old_pages), lines(new_pages));
    let old_text: Vec<&str> = old.iter().map(|l| l.text.as_str()).collect();
    let new_text: Vec<&str> = new.iter().map(|l| l.text.as_str()).collect();
    let deadline = Instant::now() + DEADLINE;
    let ops =
        capture_diff_slices_deadline(Algorithm::Patience, &old_text, &new_text, Some(deadline));

    let mut rows = Vec::with_capacity(old.len().max(new.len()));
    for op in ops {
        let (tag, old_range, new_range) = op.as_tag_tuple();
        match tag {
            DiffTag::Equal => rows.extend(old_range.zip(new_range).map(|(i, j)| Row {
                kind: Kind::Same,
                old: Some(whole(&old[i])),
                new: Some(whole(&new[j])),
            })),
            DiffTag::Delete => rows.extend(old[old_range].iter().map(removed)),
            DiffTag::Insert => rows.extend(new[new_range].iter().map(added)),
            DiffTag::Replace => replaced(&old[old_range], &new[new_range], deadline, &mut rows),
        }
    }

    let mut stats = Stats::default();
    for row in &rows {
        match row.kind {
            Kind::Added => stats.added += 1,
            Kind::Removed => stats.removed += 1,
            Kind::Changed => stats.changed += 1,
            Kind::Same => {}
        }
    }
    let coarse = Instant::now() >= deadline;
    Comparison {
        rows,
        stats,
        coarse,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    fn kinds(c: &Comparison) -> Vec<Kind> {
        c.rows.iter().map(|r| r.kind).collect()
    }

    #[test]
    fn identical_documents_have_no_changes() {
        let c = compare(&pages(&["a\nb"]), &pages(&["a\nb"]));
        assert_eq!(kinds(&c), [Kind::Same, Kind::Same]);
        assert_eq!(c.stats, Stats::default());
    }

    #[test]
    fn spacing_and_blank_lines_are_ignored() {
        let c = compare(
            &pages(&["Fiyat:   100 TL\n\n\nSon"]),
            &pages(&["Fiyat: 100 TL\nSon  "]),
        );
        assert_eq!(c.stats, Stats::default());
    }

    #[test]
    fn detects_added_and_removed_lines() {
        let c = compare(&pages(&["bir\niki"]), &pages(&["bir\niki\nüç"]));
        assert_eq!(
            c.stats,
            Stats {
                added: 1,
                removed: 0,
                changed: 0
            }
        );
        let c = compare(&pages(&["bir\niki\nüç"]), &pages(&["bir\nüç"]));
        assert_eq!(
            c.stats,
            Stats {
                added: 0,
                removed: 1,
                changed: 0
            }
        );
    }

    #[test]
    fn changed_line_marks_only_the_changed_word() {
        let c = compare(
            &pages(&["Toplam tutar 100 TL"]),
            &pages(&["Toplam tutar 250 TL"]),
        );
        assert_eq!(kinds(&c), [Kind::Changed]);
        let marked = |cell: &Cell| -> Vec<String> {
            cell.segments
                .iter()
                .filter(|s| s.changed)
                .map(|s| s.text.clone())
                .collect()
        };
        assert_eq!(marked(c.rows[0].old.as_ref().unwrap()), ["100"]);
        assert_eq!(marked(c.rows[0].new.as_ref().unwrap()), ["250"]);
        assert_eq!(
            c.rows[0].new.as_ref().unwrap().text(),
            "Toplam tutar 250 TL"
        );
    }

    #[test]
    fn inserted_line_before_an_edit_still_pairs_the_edited_line() {
        let c = compare(
            &pages(&["Ödeme süresi otuz gündür"]),
            &pages(&["Yepyeni bir madde eklendi", "Ödeme süresi altmış gündür"]),
        );
        assert_eq!(kinds(&c), [Kind::Added, Kind::Changed]);
    }

    #[test]
    fn unrelated_replacement_is_not_reported_as_an_edit() {
        let c = compare(
            &pages(&["elma armut kiraz"]),
            &pages(&["sözleşme feshedilmiştir bugün"]),
        );
        assert_eq!(
            c.stats,
            Stats {
                added: 1,
                removed: 1,
                changed: 0
            }
        );
    }

    #[test]
    fn the_most_similar_line_wins_over_the_first_similar_one() {
        let c = compare(
            &pages(&["Kira bedeli aylık 100 TL"]),
            &pages(&[
                "Kira bedeli aylık olarak ödenir",
                "Kira bedeli aylık 150 TL",
            ]),
        );
        assert_eq!(kinds(&c), [Kind::Added, Kind::Changed]);
    }

    #[test]
    fn a_changed_value_on_its_own_line_is_one_edit() {
        let c = compare(&pages(&["100,00"]), &pages(&["250,00"]));
        assert_eq!(
            c.stats,
            Stats {
                added: 0,
                removed: 0,
                changed: 1
            }
        );
    }

    #[test]
    fn a_huge_line_is_split_so_it_cannot_stall_the_window() {
        let long = "kelime ".repeat(20_000);
        let c = compare(&pages(&[&long]), &pages(&[&long]));
        assert!(c.rows.len() > 1);
        assert!(
            c.rows
                .iter()
                .all(|r| r.new.as_ref().unwrap().text().chars().count() <= MAX_LINE_CHARS)
        );
        assert_eq!(c.stats, Stats::default());
    }

    #[test]
    fn keeps_page_numbers() {
        let c = compare(&pages(&["a", "b"]), &pages(&["a", "b", "c"]));
        assert_eq!(c.rows[2].new.as_ref().unwrap().page, 3);
    }
}
