//! Notices an answer about work that never happened. Small models at times say that they changed a file
//! although they only read it, or did nothing at all.

const WORK: [&str; 15] = [
    "fixed",
    "updated",
    "changed",
    "added",
    "created",
    "wrote",
    "written",
    "renamed",
    "replaced",
    "removed",
    "implemented",
    "refactored",
    "modified",
    "deleted",
    "corrected",
];
/// What stands before such a word if the model means what it did itself.
const BEFORE: [&str; 7] = [
    "i",
    "i've",
    "i have",
    "has been",
    "have been",
    "we",
    "we've",
];
/// These can stand in between.
const FILLERS: [&str; 5] = ["now", "also", "just", "successfully", "already"];
/// A model makes these in its answer, without any tool.
const IN_ANSWER: [&str; 6] = ["plan", "summary", "list", "overview", "report", "table"];

/// Whether a tool changes nothing, so that no work was done with it.
pub fn only_looks(tool: &str) -> bool {
    matches!(
        tool,
        "read_file" | "glob" | "grep" | "web_fetch" | "web_search" | "update_tasks"
    )
}

/// Whether an answer says that the model changed something, such as "I've updated the parser."
pub fn claims_work(answer: &str) -> bool {
    let answer = answer.to_lowercase().replace('’', "'");
    let mut sentences = answer
        .split(['\n', '!', '?', ';'])
        .flat_map(|line| line.split(". "));
    sentences.any(is_claim)
}

fn is_claim(sentence: &str) -> bool {
    let is_sign = |c: char| !c.is_alphanumeric() && c != '\'';
    let words = sentence.split(is_sign).filter(|word| !word.is_empty());
    let words: Vec<&str> = words.filter(|word| !FILLERS.contains(word)).collect();
    if words.iter().any(|word| IN_ANSWER.contains(word)) {
        return false;
    }
    let is_before = |words: &[&str]| {
        BEFORE.iter().any(|before| {
            let before: Vec<&str> = before.split(' ').collect();
            words.ends_with(&before)
        })
    };
    let mut places = words.iter().enumerate();
    places.any(|(index, word)| WORK.contains(word) && is_before(&words[..index]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_is_told_from_findings() {
        for text in [
            "I've updated `src/a.js`.",
            "Done. I have now successfully renamed getUser to findUser.",
            "The bug is fixed:\n- The file has been changed.",
        ] {
            assert!(claims_work(text), "{text}");
        }
        for text in [
            "The bug is in `a.js`. It was added in version 2.",
            "I have written a plan.",
            "I haven't changed anything.",
            "I can change it. The value would have to be updated.",
            "",
        ] {
            assert!(!claims_work(text), "{text}");
        }
    }
}
