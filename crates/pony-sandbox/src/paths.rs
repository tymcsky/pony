//! Finds paths in what a command printed.

/// Words with which programs say that something did not work.
const FAILURES: [&str; 11] = [
    "cannot",
    "can't",
    "could not",
    "couldn't",
    "failed",
    "failure",
    "unable",
    "denied",
    "error",
    "not found",
    "not exist",
];

/// The first path below `profile` that is in none of the `open` folders. A line close to it has to
/// tell of a failure, because many programs print paths that do no harm.
pub fn closed(text: &str, profile: &str, open: &[String]) -> Option<String> {
    let (profile, lines) = (plain(profile), text.lines().collect::<Vec<_>>());
    let open: Vec<_> = open.iter().map(|folder| plain(folder)).collect();
    for (index, line) in lines.iter().enumerate() {
        // Same length, so that places in it are places in the line.
        let same = plain(line);
        for (start, _) in same.match_indices(&profile) {
            let rest = &same[start..];
            // Within quotes a path can contain spaces.
            let quote = line[..start].chars().next_back();
            let quote = quote.filter(|c| matches!(c, '\'' | '"' | '`'));
            let end = rest.find(|c: char| match quote {
                Some(quote) => c == quote,
                None => c.is_whitespace() || "'\"`<>|*?;,()".contains(c),
            });
            let path = &rest[..end.unwrap_or(rest.len())];
            let path = path.trim_end_matches(['.', ':', '/']);
            // PowerShell shortens long paths, so that they no longer say where a file is.
            if path.contains("...") {
                continue;
            }
            if !is_inside(path, &profile) || open.iter().any(|folder| is_in(path, folder)) {
                continue;
            }
            // PowerShell breaks its messages into short lines.
            let near = &lines[index.saturating_sub(1)..lines.len().min(index + 2)];
            let near = near.join(" ").to_ascii_lowercase();
            if FAILURES.iter().any(|word| near.contains(word)) {
                return Some(line[start..start + path.len()].to_owned());
            }
        }
    }
    None
}

/// Windows takes both slashes, and does not tell capital letters from small ones.
fn plain(path: &str) -> String {
    path.to_ascii_lowercase().replace('\\', "/")
}

fn is_inside(path: &str, folder: &str) -> bool {
    let rest = path.strip_prefix(folder);
    rest.is_some_and(|rest| rest.starts_with('/'))
}

fn is_in(path: &str, folder: &str) -> bool {
    path == folder || is_inside(path, folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_paths_are_found_next_to_failures() {
        let open = [r"C:\Users\Ada\game", r"C:\Users\Ada\.cargo"].map(String::from);
        let find = |text: &str| closed(text, r"C:\Users\Ada", &open);
        let settings = "C:/Users/Ada/AppData/Roaming/Godot";
        for text in [
            format!("ERROR: Could not create directory: '{settings}'."),
            format!("Cannot write {settings}: it is closed"),
            format!("Get-Item : Cannot find path\n'{settings}' because it does\nnot exist."),
        ] {
            assert_eq!(find(&text).as_deref(), Some(settings), "{text}");
        }
        let spaces = r"error: 'c:\users\ada\My Games\é.txt' is missing";
        assert_eq!(find(spaces).unwrap(), r"c:\users\ada\My Games\é.txt");
        for text in [
            format!("Saved to {settings}"),
            format!("{settings}\n\n\nerror: something else"),
            r"error in C:\Users\Ada\game\main.gd".into(),
            r"error: could not compile C:\Users\Ada\.cargo\registry\x.rs:3".into(),
            r"error: C:\Users\Adam\x is not found".into(),
            r"error: C:\Users\Ada is not found".into(),
            r"ObjectNotFound: (C:\Users\Ada\...ble_console.exe:String) []".into(),
        ] {
            assert_eq!(find(&text), None, "{text}");
        }
    }
}
