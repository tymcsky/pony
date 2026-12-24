//! Paths that start with the user's own folder: `$env:USERPROFILE`, `$HOME` and `~`.
//!
//! Other variables stay unknown inside a path. One that the script sets could still be empty when it
//! is used, and the path would then lead somewhere else.

use super::{Files, Parser, files};

impl<'a> Parser<'a> {
    /// Takes a variable that holds the user's folder.
    pub(super) fn user_folder(&mut self) -> Option<&'a str> {
        let folder = self.user_folder?;
        let after = ["$env:USERPROFILE", "$HOME"].iter().find_map(|name| {
            let start = self.rest.get(..name.len())?;
            start
                .eq_ignore_ascii_case(name)
                .then(|| &self.rest[name.len()..])
        })?;
        // These would belong to the name.
        if after.starts_with(|c: char| c.is_alphanumeric() || "_:?".contains(c)) {
            return None;
        }
        self.rest = after;
        Some(folder)
    }

    /// An argument without quotes such as `$env:USERPROFILE\x`.
    pub(super) fn path_in_user_folder(&mut self, is_git: bool) -> Option<String> {
        let before = self.rest;
        let path = self.user_folder().and_then(|folder| {
            let is_path = self.rest.starts_with(['\\', '/']);
            let below = is_path.then(|| self.bare_word(is_git))??;
            Some(format!("{folder}{below}"))
        });
        if path.is_none() {
            self.rest = before;
        }
        path
    }

    /// What a path stands for, also if it starts with `~`.
    pub(super) fn files(&self, path: &str) -> Option<Files> {
        let below = path.strip_prefix('~');
        match below.filter(|below| below.is_empty() || below.starts_with(['\\', '/'])) {
            Some(below) => files(&format!("{}{below}", self.user_folder?)),
            None => files(path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Read, reads};

    #[test]
    fn paths_in_the_folder_of_the_user_are_known() {
        for script in [
            r"ls $env:USERPROFILE\a\b -Recurse -Force | Select-Object FullName, Length",
            r#"ls "$env:UserProfile\a\b""#,
            r"ls $HOME/a/b",
            r#"ls "$home\a\b" 2>$null"#,
            r"ls ~\a\b",
            r"ls '~/a/b'",
            r#"$p = "$env:USERPROFILE\a\b"; ls $p"#,
        ] {
            let read = Read::Names("C:/Users/u v/a/b".into());
            assert_eq!(
                reads(script, Some(r"C:\Users\u v")),
                Some(vec![read]),
                "{script}"
            );
        }
    }

    #[test]
    fn other_variables_and_changes_are_refused() {
        for script in [
            "$env:USERPROFILE = 'C:\\x'; ls $env:USERPROFILE\\a",
            "$env:USERPROFILE += 'x'",
            "$home = 'C:\\x'; ls ~\\a",
            "ls $env:USERPROFILES\\a",
            "ls $env:USERPROFILE\\$x",
            "ls \"$env:USERPROFILE\\$env:SECRET\"",
            "ls $home?\\a",
            "ls $env:SECRET\\a",
            "ls ~other\\a",
            "if ($false) { $x = 'C:\\ok' }; gc \"$x\\secret\"",
            "if ($false) { $x = 'C:\\ok' }; gc $x\\secret",
            "ls ~\\a > ~\\b",
        ] {
            assert_eq!(reads(script, Some("C:\\Users\\u")), None, "{script}");
        }
        assert_eq!(reads("ls $env:USERPROFILE\\a", None), None);
    }
}
