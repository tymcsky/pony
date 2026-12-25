//! Picks the parts of a long page that fit what the model looks for, so that the rest does not fill its
//! conversation.

use std::{collections::HashSet, ops::Range};

/// How long a part is at least, if the page goes on, and at most.
const MIN_BYTES: usize = 400;
const MAX_BYTES: usize = 1_500;
/// Parts that are rated lower than this share of the best one only take up room.
const MIN_SHARE: f64 = 0.5;
/// What a part counts that is only a list of links, such as a table of contents. It names everything
/// and says nothing.
const LINKS_COUNT: f64 = 0.1;

/// A piece of the page with the title above it.
struct Part<'a> {
    range: Range<usize>,
    heading: &'a str,
    score: f64,
}

/// The parts of `text` that fit `words` best, in the order of the page and together at most about `max`
/// bytes. `None` if no part has any of the words.
pub fn find(text: &str, words: &str, max: usize) -> Option<String> {
    let mut parts = split(text);
    rate(text, &mut parts, &terms(words));
    let mut best: Vec<usize> = (0..parts.len()).collect();
    let top = parts.iter().map(|part| part.score).fold(0.0, f64::max);
    best.retain(|index| parts[*index].score > top * MIN_SHARE);
    // The sort is stable, so of equal parts the first ones win.
    best.sort_by(|a, b| parts[*b].score.total_cmp(&parts[*a].score));
    let (mut room, mut chosen) = (max, Vec::new());
    for index in best {
        // The best part has to come in any case.
        match room.checked_sub(parts[index].range.len()) {
            Some(left) => room = left,
            None if chosen.is_empty() => room = 0,
            None => continue,
        }
        chosen.push(index);
    }
    chosen.sort_unstable();
    (!chosen.is_empty()).then(|| join(text, &parts, &chosen))
}

/// The words to look for, in small letters. Very short ones are in every part.
fn terms(words: &str) -> HashSet<String> {
    let words = words.to_lowercase();
    let words = words.split(|c: char| !c.is_alphanumeric());
    let is_long = |word: &&str| word.len() > 2 || word.contains(|c: char| c.is_ascii_digit());
    words.filter(is_long).map(String::from).collect()
}

/// Splits at empty lines and before titles, and long pieces at the ends of lines or anywhere.
fn split(text: &str) -> Vec<Part<'_>> {
    let mut parts = Vec::new();
    let (mut start, mut end, mut heading) = (0, 0, "");
    let mut in_code = false;
    let mut push = |range: Range<usize>, heading| {
        if !text[range.clone()].trim().is_empty() {
            let score = 0.0;
            parts.push(Part {
                range,
                heading,
                score,
            });
        }
    };
    for line in text.split_inclusive('\n') {
        in_code ^= line.trim_start().starts_with("```");
        let is_heading = !in_code && line.starts_with('#');
        let is_gap = !in_code && line.trim().is_empty() && end - start >= MIN_BYTES;
        let is_full = end - start + line.len() > MAX_BYTES;
        if is_heading || is_gap || is_full {
            push(start..end, heading);
            start = end;
        }
        if is_heading {
            heading = line.trim();
        }
        end += line.len();
        while end - start > MAX_BYTES {
            let cut = text.floor_char_boundary(start + MAX_BYTES);
            push(start..cut, heading);
            start = cut;
        }
    }
    push(start..end, heading);
    parts
}

/// Rates each part by the words that it has. A word that few parts have counts more, and one in the
/// title above it counts too.
fn rate(text: &str, parts: &mut [Part], terms: &HashSet<String>) {
    let read: Vec<_> = parts
        .iter()
        .map(|part| {
            let (own, is_links) = without_links(&text[part.range.clone()].to_lowercase());
            (own, without_links(&part.heading.to_lowercase()).0, is_links)
        })
        .collect();
    for term in terms {
        let has = read.iter().filter(|(own, ..)| own.contains(term)).count();
        let weight = (1.0 + parts.len() as f64 / (1.0 + has as f64)).ln();
        for (part, (own, heading, _)) in parts.iter_mut().zip(&read) {
            let in_own = if own.contains(term) { weight } else { 0.0 };
            let in_heading = if heading.contains(term) {
                weight / 2.0
            } else {
                0.0
            };
            part.score += in_own + in_heading;
        }
    }
    for (part, (_, _, is_links)) in parts.iter_mut().zip(&read) {
        if *is_links {
            part.score *= LINKS_COUNT;
        }
    }
}

/// The text without the addresses of its links, and whether most of it is links.
fn without_links(text: &str) -> (String, bool) {
    let (mut plain, mut linked) = (String::new(), 0);
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("](") {
        plain.push_str(before);
        let label = before.rfind('[').map_or(before, |start| &before[start..]);
        linked += letters(label);
        let end = after.find([')', '\n']).unwrap_or(after.len());
        rest = &after[end..];
    }
    plain.push_str(rest);
    let is_links = linked * 3 > letters(&plain) * 2;
    (plain, is_links)
}

fn letters(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

/// Puts the parts together, with the title above each one and a mark where something is left out.
fn join(text: &str, parts: &[Part], chosen: &[usize]) -> String {
    let mut found = String::new();
    let (mut end, mut heading) = (0, "");
    for part in chosen.iter().map(|index| &parts[*index]) {
        let mut own = &text[part.range.clone()];
        let is_apart = !text[end..part.range.start].trim().is_empty();
        if is_apart {
            found.push_str("\n[…]\n\n");
            own = own.trim_start_matches(['\r', '\n']);
        }
        if part.heading != heading && !own.trim_start().starts_with(part.heading) {
            found.push_str(part.heading);
            found.push_str("\n\n");
        }
        found.push_str(own);
        (end, heading) = (part.range.end, part.heading);
    }
    if !text[end..].trim().is_empty() {
        found.push_str("\n[…]");
    }
    found.trim().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page with sections about other things around the one with the answer.
    fn page() -> String {
        let filler = |name: &str| format!("## {name}\n\n{}\n\n", "Some other text. ".repeat(60));
        let answer = "## Colors\n\nA color in the file has four numbers.\n\n```\ntint = rgba(1, 0, 0, 1)\n```\n\n";
        format!(
            "# The file format\n\n{}{}{answer}{}",
            filler("Install"),
            filler("Keys"),
            filler("Licence")
        )
    }

    #[test]
    fn only_the_parts_that_fit_come_back() {
        let page = page();
        let found = find(&page, "How is a color (tint) written?", 1_000).unwrap();
        assert!(found.contains("## Colors\n\nA color in the file has four numbers."));
        assert!(found.contains("tint = rgba(1, 0, 0, 1)"), "{found}");
        assert!(
            found.starts_with("[…]") && found.ends_with("[…]"),
            "{found}"
        );
        assert!(found.len() < 1_100 && page.len() > 3_000);
        assert_eq!(find(&page, "database", 1_000), None);
        assert_eq!(find(&page, "", 1_000), None);
    }

    #[test]
    fn a_part_comes_with_the_title_above_it() {
        let long = "Nothing here. ".repeat(40);
        let page = format!("# Doors\n\n{long}\n\nPress E to open.\n\n{long}\n\n# Cars\n\n{long}");
        let found = find(&page, "press", 700).unwrap();
        assert!(found.contains("# Doors\n\nPress E to open."), "{found}");
    }

    #[test]
    fn a_table_of_contents_does_not_take_the_place_of_the_text() {
        let link = |name: &str| format!("* [Set {name}](page.html#set-{name})\n");
        let links: String = ["speed", "size", "color"].map(link).concat();
        let long = "Nothing here. ".repeat(40);
        let page =
            format!("# Page\n\n{links}\n## Set speed\n\nIt is a number.\n\n## Rest\n\n{long}");
        let found = find(&page, "set speed", 900).unwrap();
        assert!(found.contains("It is a number."), "{found}");
        assert!(!found.contains("page.html"), "{found}");
    }

    #[test]
    fn text_without_lines_is_split_too() {
        let page = format!("{}needle{}", "é".repeat(5_000), "ü".repeat(5_000));
        let found = find(&page, "needle", 100).unwrap();
        assert!(found.contains("needle") && found.len() < MAX_BYTES + 20);
    }

    #[test]
    fn a_rare_word_counts_more_than_a_common_one() {
        let common = "The engine has a setting for the engine. ".repeat(20);
        let page = format!("{common}\n\n{common}\n\nSet max_speed to 9.\n\n{common}\n\n{common}");
        let found = find(&page, "engine setting max_speed", 900).unwrap();
        assert!(found.contains("max_speed"), "{found}");
    }
}
