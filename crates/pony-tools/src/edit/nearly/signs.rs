//! Signs that look alike, such as curly and straight quotes. Models mix them up when they copy.

use super::{MIN_LETTERS, letters_in};

/// Replaces `old` if it occurs once apart from such signs. The parts that the edit does not change keep
/// the signs of the file.
pub fn replace(text: &str, old: &str, new: &str) -> Option<String> {
    if letters_in(old) < MIN_LETTERS {
        return None;
    }
    let (plain_text, plain_old) = (plain(text), plain(old));
    let mut places = plain_text.match_indices(&plain_old);
    let (place, None) = (places.next()?.0, places.next()) else {
        return None;
    };
    // Each sign became one character, so characters can be counted although bytes cannot.
    let start = byte_of(text, plain_text[..place].chars().count());
    let end = start + byte_of(&text[start..], old.chars().count());
    let found = &text[start..end];

    let same = |(a, b): &(char, char)| plain_sign(*a) == plain_sign(*b);
    let first = found.chars().zip(new.chars()).take_while(same).count();
    let most = found.chars().count().min(new.chars().count()) - first;
    let backwards = found.chars().rev().zip(new.chars().rev());
    let last = backwards.take_while(same).count().min(most);

    let kept_start = byte_of(found, first);
    let kept_end = byte_of(found, found.chars().count() - last);
    let changed: String = new
        .chars()
        .skip(first)
        .take(new.chars().count() - first - last)
        .collect();
    // A model that wrote other signs than a plain file has them would also put them into its new text.
    let changed = match found.is_ascii() {
        true => plain(&changed),
        false => changed,
    };
    Some(format!(
        "{}{}{changed}{}{}",
        &text[..start],
        &found[..kept_start],
        &found[kept_end..],
        &text[end..]
    ))
}

fn byte_of(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(index, _)| index)
}

fn plain(text: &str) -> String {
    text.chars().map(plain_sign).collect()
}

fn plain_sign(c: char) -> char {
    match c {
        '\u{2018}'..='\u{201b}' => '\'',
        '\u{201c}'..='\u{201f}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{a0}' | '\u{2002}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => ' ',
        c => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_that_look_alike_match() {
        let file = "say(“it’s fine”);\nlog(“it’s over”);\n";
        let new = replace(file, "say(\"it's fine\")", "say(\"it's good\")");
        // What stays keeps its curly quotes.
        assert_eq!(new.unwrap(), "say(“it’s good”);\nlog(“it’s over”);\n");
        let new = replace("a = \"first one\"\n", "a = “first one”", "a = “second”");
        assert_eq!(new.unwrap(), "a = \"second\"\n");
        let new = replace("1 – first part – end", "first part - end", "first part");
        assert_eq!(new.unwrap(), "1 – first part");
    }

    #[test]
    fn unclear_places_are_left_alone() {
        assert_eq!(replace("“a”", "\"a\"", "b"), None);
        let twice = "“the same”\n\"the same\"\n";
        assert_eq!(replace(twice, "'the same'", "x"), None);
        assert_eq!(replace(twice, "\"the same\"", "x"), None);
    }
}
