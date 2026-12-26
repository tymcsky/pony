//! What other coding agents call the same tools and fields. Models have seen many of them in training,
//! and use such a name at times although they were told Pony's.

use serde_json::{Map, Value};

/// Pony's name for a tool that does not exist under the name that the model used. `exists` says which
/// ones do.
pub fn tool(name: &str, exists: impl Fn(&str) -> bool) -> Option<&'static str> {
    // Some models put a namespace in front, such as `functions.shell`.
    let name = name.rsplit(['.', ':', '/']).next().unwrap_or(name);
    let plain: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    // They also say what to do with it, as in `use_shell` or `grep_tool`.
    let plain = plain.strip_prefix("use").unwrap_or(&plain);
    let plain = plain.strip_suffix("tool").unwrap_or(plain);
    let known = match plain {
        "bash" | "sh" | "shell" | "powershell" | "terminal" | "execute" | "exec" | "runcommand"
        | "executecommand" | "runshellcommand" | "runterminalcmd" | "shellcommand"
        | "runinterminal" => "shell",
        "read" | "readfile" | "view" | "viewfile" | "cat" | "openfile" => "read_file",
        "write" | "writefile" | "createfile" | "writetofile" | "newfile" => "write_file",
        "edit" | "editfile" | "strreplace" | "replaceinfile" | "searchreplace" => "edit_file",
        "glob" | "findfiles" | "filesearch" | "globsearch" => "glob",
        "grep" | "rg" | "ripgrep" | "searchfiles" | "grepsearch" | "searchfilecontent" => "grep",
        "webfetch" | "fetch" | "fetchurl" | "openurl" => "web_fetch",
        "websearch" | "searchweb" | "googlewebsearch" => "web_search",
        _ => return None,
    };
    exists(known).then_some(known)
}

/// Gives the fields of a call Pony's names. A field that has its right name already wins.
pub fn fields(tool: &str, input: &mut Value) {
    let renamed: &[(&str, &str)] = match tool {
        "read_file" | "write_file" => &[
            ("file_path", "path"),
            ("filePath", "path"),
            ("filename", "path"),
            ("file", "path"),
        ],
        "edit_file" => &[
            ("file_path", "path"),
            ("filePath", "path"),
            ("filename", "path"),
            ("file", "path"),
            ("old_string", "old_text"),
            ("oldString", "old_text"),
            ("old_str", "old_text"),
            ("new_string", "new_text"),
            ("newString", "new_text"),
            ("new_str", "new_text"),
            ("replaceAll", "replace_all"),
        ],
        "shell" => &[("cmd", "command"), ("run_in_background", "background")],
        _ => return,
    };
    let Some(input) = input.as_object_mut() else {
        return;
    };
    for (other, name) in renamed {
        rename(input, other, name);
    }
}

fn rename(input: &mut Map<String, Value>, from: &str, to: &str) {
    if !input.contains_key(to)
        && let Some(value) = input.remove(from)
    {
        input.insert(to.into(), value);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_names_of_other_agents_are_understood() {
        let all = |name: &str| tool(name, |_| true);
        assert_eq!(all("bash"), Some("shell"));
        assert_eq!(all("run_shell_command"), Some("shell"));
        assert_eq!(all("functions.Read"), Some("read_file"));
        assert_eq!(all("ReadFile"), Some("read_file"));
        assert_eq!(all("str_replace"), Some("edit_file"));
        assert_eq!(all("use_shell"), Some("shell"));
        assert_eq!(all("grep_tool"), Some("grep"));
        assert_eq!(all("delete_everything"), None);
        // An agent that may not run commands does not get them this way.
        assert_eq!(tool("bash", |name| name != "shell"), None);
    }

    #[test]
    fn fields_get_their_right_names() {
        let mut input = json!({"filePath": "a", "oldString": "b", "new_string": "c"});
        fields("edit_file", &mut input);
        assert_eq!(
            input,
            json!({"path": "a", "old_text": "b", "new_text": "c"})
        );
        let mut input = json!({"path": "a", "file": "b"});
        fields("read_file", &mut input);
        assert_eq!(input, json!({"path": "a", "file": "b"}));
        let mut input = json!({"file_path": "a"});
        fields("mcp__other__tool", &mut input);
        assert_eq!(input, json!({"file_path": "a"}));
    }
}
