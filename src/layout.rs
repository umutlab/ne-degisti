//! Word wrapping for fixed width (monospace) cells.
use crate::diff::Segment;

/// Splits `segments` into lines of at most `width` characters,
/// preferring to break after a space.
pub fn wrap(segments: &[Segment], width: usize) -> Vec<Vec<Segment>> {
    let width = width.max(1);
    let chars: Vec<(char, bool)> = segments
        .iter()
        .flat_map(|s| s.text.chars().map(move |c| (c, s.changed)))
        .collect();

    let mut lines = Vec::new();
    let mut start = 0;
    loop {
        let rest = &chars[start..];
        let take = if rest.len() <= width {
            rest.len()
        } else {
            rest[..width]
                .iter()
                .rposition(|(c, _)| *c == ' ')
                .map_or(width, |space| space + 1)
        };
        let mut line: Vec<Segment> = Vec::new();
        for &(c, changed) in &rest[..take] {
            match line.last_mut() {
                Some(last) if last.changed == changed => last.text.push(c),
                _ => line.push(Segment {
                    text: c.to_string(),
                    changed,
                }),
            }
        }
        lines.push(line);
        start += take;
        if start >= chars.len() {
            return lines;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(t: &str, changed: bool) -> Segment {
        Segment {
            text: t.into(),
            changed,
        }
    }

    fn joined(lines: &[Vec<Segment>]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.iter().map(|s| s.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn short_text_stays_on_one_line() {
        assert_eq!(joined(&wrap(&[seg("kısa", false)], 10)), ["kısa"]);
    }

    #[test]
    fn breaks_at_spaces_and_keeps_highlighting() {
        let lines = wrap(&[seg("aaa bbb ", false), seg("ccc", true)], 8);
        assert_eq!(joined(&lines), ["aaa bbb ", "ccc"]);
        assert!(lines[1][0].changed);
    }

    #[test]
    fn splits_a_word_longer_than_the_width_by_characters() {
        assert_eq!(
            joined(&wrap(&[seg("şşşşşşş", false)], 3)),
            ["şşş", "şşş", "ş"]
        );
    }

    #[test]
    fn empty_input_still_occupies_one_line() {
        assert_eq!(wrap(&[], 10).len(), 1);
    }
}
