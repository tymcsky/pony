//! Edits whose old text has one sign wrong in one of its lines, such as `\b` in a pattern where the file has `\B`.
//! If the edit replaces that line, it does not matter what was there. If the new text has the same slip, it is
//! corrected there too, because the model meant to leave that part as it is.
//! Other quotes in that line do not count, because models mix them up as well.

use super::indentation;

/// In a shorter line, one other sign could be meant, as in `a = 1`.
const MIN_LINE: usize = 20;
/// How many signs around the wrong one show whether the new text has it too.
const AROUND: usize = 3;

pub fn replace(text: &str, old: &str, new: &str) -> Option<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let wanted: Vec<&str> = old.split_inclusive('\n').collect();
    if wanted.is_empty() {
        return None;
    }
    let mut places = lines
        .windows(wanted.len())
        .enumerate()
        .filter_map(|(start, place)| {
            let wrong = wrong_part(place, &wanted)?;
            Some((start, wrong))
        });
    let (Some((start, wrong)), None) = (places.next(), places.next()) else {
        return None;
    };
    let new = new.replace(&wrong.written, &wrong.meant);
    if new == old.replace(&wrong.written, &wrong.meant) {
        return None;
    }
    let end = start + wanted.len();
    let found = &lines[start..end];
    let mut new = indentation::fitted(found, &wanted, &new)?;
    if !old.ends_with('\n') {
        let last = found.last()?;
        new.push_str(&last[last.trim_end_matches(['\r', '\n']).len()..]);
    }
    Some([&lines[..start].concat(), &*new, &lines[end..].concat()].concat())
}

/// A wrong sign with the signs around it.
struct Slip {
    written: String,
    meant: String,
}

/// The slip in these lines, if they differ in nothing else.
fn wrong_part(place: &[&str], wanted: &[&str]) -> Option<Slip> {
    let pairs = place.iter().zip(wanted);
    let mut others = pairs
        .map(|(line, old)| (line.trim(), old.trim()))
        .filter(|(line, old)| line != old);
    let (line, old) = others.next().filter(|(line, _)| line.len() >= MIN_LINE)?;
    if others.next().is_some() {
        return None;
    }
    let (line, old): (Vec<char>, Vec<char>) = (line.chars().collect(), old.chars().collect());
    let start = line
        .iter()
        .zip(&old)
        .take_while(|(a, b)| is_alike(**a, **b))
        .count();
    let ends = line[start..].iter().rev().zip(old[start..].iter().rev());
    let end = ends.take_while(|(a, b)| is_alike(**a, **b)).count();
    if line.len() - start - end > 1 || old.len() - start - end > 1 {
        return None;
    }
    let from = start.saturating_sub(AROUND);
    let old_end = old.len() - end;
    let to = (old_end + AROUND).min(old.len());
    // The signs around it stay as the model wrote them, because its quotes have to fit each other.
    let with = |sign: &[char]| [&old[from..start], sign, &old[old_end..to]].concat();
    Some(Slip {
        written: with(&old[start..old_end]).iter().collect(),
        meant: with(&line[start..line.len() - end]).iter().collect(),
    })
}

fn is_alike(a: char, b: char) -> bool {
    let is_quote = |c| matches!(c, '"' | '\'');
    a == b || is_quote(a) && is_quote(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "\
export function price(value) {
  return value.replace(/\\B(?=(\\d{3})+\\.)/g, \",\");
}

export const a = 1;
";

    #[test]
    fn a_line_with_one_wrong_sign_can_be_replaced() {
        let old = "export function price(value) {\n\treturn value.replace(/\\b(?=(\\d{3})+\\.)/g, \",\");\n}";
        let new = "export function price(value) {\n\treturn format(value);\n}";
        let expected =
            "export function price(value) {\n  return format(value);\n}\n\nexport const a = 1;\n";
        assert_eq!(replace(FILE, old, new).as_deref(), Some(expected));
        let quotes = old.replace('"', "'");
        assert_eq!(replace(FILE, &quotes, new).as_deref(), Some(expected));
        // The place is not clear.
        assert_eq!(replace(&FILE.repeat(2), old, new), None);
        // The new text has the same slip.
        let copied = replace(FILE, old, &old.replace("value.", "text."));
        assert_eq!(copied, Some(FILE.replace("value.", "text.")));
        // More than one sign is wrong.
        assert_eq!(replace(FILE, &old.replace("{3}", "{2}"), new), None);
        assert_eq!(replace(FILE, "export const a = 2;", "x"), None);
    }
}
