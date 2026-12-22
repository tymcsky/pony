//! Changes the user's settings file. Comments, the order and everything that is not changed stay as
//! the user wrote them.

use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Write},
    path::{Path, PathBuf},
};

use pony_protocol::daemon::{SettingChange, SettingsInfo};
use serde_json::Value;
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike};

use super::{SettingsError, check};

/// Longer lists get a line for each entry.
const MAX_LIST_LINE: usize = 90;

/// The user's settings file, as it was when it was read.
pub struct SettingsFile {
    path: PathBuf,
    text: String,
}

impl SettingsFile {
    pub fn read(home: &Path) -> Result<Self, SettingsError> {
        let path = home.join("config.toml");
        match fs::read_to_string(&path) {
            Ok(text) => Ok(SettingsFile { path, text }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let text = String::new();
                Ok(SettingsFile { path, text })
            }
            Err(error) => Err(SettingsError::Read(path, error)),
        }
    }

    pub fn version(&self) -> String {
        let mut hasher = DefaultHasher::new();
        self.text.hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    }

    /// What is set in the file. Nothing if it is not valid TOML.
    pub fn values(&self) -> Value {
        let table = toml::from_str::<toml::Table>(&self.text).unwrap_or_default();
        serde_json::to_value(table).unwrap_or_default()
    }

    pub fn info(&self) -> SettingsInfo {
        let problem = check(&self.path, &self.text).err();
        SettingsInfo {
            path: self.path.clone(),
            text: self.text.clone(),
            version: self.version(),
            values: self.values(),
            problem: problem.map(|error| error.to_string()),
        }
    }

    /// Writes all changes or, if the result would not be valid, none.
    pub fn change(&mut self, changes: &[SettingChange]) -> Result<(), SettingsError> {
        let invalid = |error: String| SettingsError::Invalid(self.path.clone(), error);
        let document = self.text.parse::<DocumentMut>();
        let mut document = document.map_err(|error| invalid(error.to_string()))?;
        for SettingChange { path, value } in changes {
            let [parents @ .., name] = &path[..] else {
                return Err(invalid("a change names no setting".into()));
            };
            set(document.as_table_mut(), parents, name, value)
                .map_err(|error| invalid(format!("{}: {error}", path.join("."))))?;
        }
        let mut text = document.to_string();
        if self.text.contains("\r\n") {
            text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        self.write(text)
    }

    /// Replaces the whole text, if it is valid.
    pub fn write(&mut self, text: String) -> Result<(), SettingsError> {
        check(&self.path, &text)?;
        let failed = |error| SettingsError::Write(self.path.clone(), error);
        // The file can be a link into a folder where the user keeps such files.
        let real = pony_tools::paths::canonical(&self.path).unwrap_or_else(|_| self.path.clone());
        let folder = real.parent().unwrap_or(&real);
        fs::create_dir_all(folder).map_err(failed)?;
        // Nobody ever reads half of it.
        let mut new = tempfile::NamedTempFile::new_in(folder).map_err(failed)?;
        new.write_all(text.as_bytes()).map_err(failed)?;
        if let Ok(data) = fs::metadata(&real) {
            let _ = new.as_file().set_permissions(data.permissions());
        }
        new.persist(&real).map_err(|error| failed(error.error))?;
        self.text = text;
        Ok(())
    }
}

fn set(root: &mut Table, parents: &[String], name: &str, value: &Value) -> Result<(), String> {
    let mut table: &mut dyn TableLike = root;
    for parent in parents {
        if !table.contains_key(parent) {
            if value.is_null() {
                return Ok(());
            }
            let mut new = Table::new();
            new.set_implicit(true);
            table.insert(parent, Item::Table(new));
        }
        let next = table.get_mut(parent).and_then(Item::as_table_like_mut);
        table = next.ok_or_else(|| format!("{parent} is not a table"))?;
    }
    if value.is_null() {
        table.remove(name);
        return Ok(());
    }
    let is_tables = |item: &Item| item.is_table() || item.is_array_of_tables();
    let has_tables = value.is_object() || value.as_array().is_some_and(|list| !list.is_empty());
    if table.get(name).is_some_and(is_tables) && !has_tables {
        table.remove(name);
    }
    match table.get_mut(name) {
        Some(item) => update(item, value),
        None => {
            table.insert(name, item(value)?);
            Ok(())
        }
    }
}

/// Changes only what differs, so that comments stay.
fn update(old: &mut Item, new: &Value) -> Result<(), String> {
    if let (Value::Object(new), Some(table)) = (new, old.as_table_like_mut()) {
        let names: Vec<String> = table.iter().map(|(name, _)| name.to_owned()).collect();
        for name in names.iter().filter(|name| !new.contains_key(*name)) {
            table.remove(name);
        }
        for (name, value) in new.iter().filter(|(_, value)| !value.is_null()) {
            match table.get_mut(name) {
                Some(item) => update(item, value)?,
                None => drop(table.insert(name, item(value)?)),
            }
        }
        return Ok(());
    }
    if let (Value::Array(new), Some(tables)) = (new, old.as_array_of_tables_mut())
        && new.iter().all(Value::is_object)
        && !new.is_empty()
    {
        while tables.len() > new.len() {
            tables.remove(tables.len() - 1);
        }
        for (index, value) in new.iter().enumerate() {
            match tables.get_mut(index) {
                Some(table) => {
                    let mut whole = Item::Table(std::mem::take(table));
                    update(&mut whole, value)?;
                    *table = whole.into_table().map_err(|_| "it is not a table")?;
                }
                None => tables.push(table(value)?),
            }
        }
        return Ok(());
    }
    if let (Value::Array(new), Some(list)) = (new, old.as_array_mut()) {
        return update_list(list, new);
    }
    let mut new = item(new)?;
    if let (Some(old), Some(new)) = (old.as_value(), new.as_value_mut()) {
        if json(old).is_some() && json(old) == json(new) {
            return Ok(());
        }
        // A comment behind the value is part of this.
        *new.decor_mut() = old.decor().clone();
    }
    *old = new;
    Ok(())
}

/// Keeps the entries that stay, with the comments behind them. Usually some were taken out, or added
/// at the end.
fn update_list(list: &mut Array, new: &[Value]) -> Result<(), String> {
    let old = std::mem::take(list);
    list.set_trailing(old.trailing().clone());
    list.set_trailing_comma(old.trailing_comma());
    let mut new = new.iter().peekable();
    // What is behind an entry on its line is saved in front of the next one.
    let mut behind = None;
    let mut before_each = None;
    let count = old.len();
    let mut last_stays = true;
    for (index, entry) in old.iter().enumerate() {
        let prefix = entry.decor().prefix().and_then(|prefix| prefix.as_str());
        let prefix = prefix.unwrap_or_default();
        let (comment, start) = match prefix.find('\n') {
            Some(at) => prefix.split_at(at),
            None => ("", prefix),
        };
        if prefix.contains('\n') {
            before_each = prefix.rfind('\n').map(|at| prefix[at..].to_owned());
        }
        let behind_last = behind.get_or_insert_with(|| comment.to_owned()).clone();
        if new
            .peek()
            .is_none_or(|value| json(entry).as_ref() != Some(*value))
        {
            last_stays = false;
            continue;
        }
        last_stays = true;
        new.next();
        let mut entry = entry.clone();
        entry
            .decor_mut()
            .set_prefix(format!("{behind_last}{start}"));
        list.push_formatted(entry);
        // The comment of the last entry is behind the list already.
        behind = (index + 1 == count).then(String::new);
    }
    if !last_stays {
        let end = old.trailing().as_str().unwrap_or_default();
        let end = end.find('\n').map_or("", |at| &end[at..]);
        let comment = behind.clone().filter(|_| new.peek().is_none());
        list.set_trailing(format!("{}{end}", comment.unwrap_or_default()));
    }
    for value in new {
        let mut entry = plain(value)?;
        let comment = behind.replace(String::new()).unwrap_or_default();
        match &before_each {
            Some(start) => {
                entry.decor_mut().set_prefix(format!("{comment}{start}"));
                list.push_formatted(entry);
            }
            None => list.push(entry),
        }
    }
    Ok(())
}

fn json(value: &toml_edit::Value) -> Option<Value> {
    match value {
        toml_edit::Value::String(text) => Some(text.value().as_str().into()),
        toml_edit::Value::Integer(number) => Some((*number.value()).into()),
        toml_edit::Value::Float(number) => Some((*number.value()).into()),
        toml_edit::Value::Boolean(value) => Some((*value.value()).into()),
        _ => None,
    }
}

/// A new entry of a table.
fn item(value: &Value) -> Result<Item, String> {
    Ok(match value {
        Value::Object(_) => Item::Table(table(value)?),
        Value::Array(list) if !list.is_empty() && list.iter().all(Value::is_object) => {
            let tables = list.iter().map(table).collect::<Result<Vec<_>, _>>()?;
            Item::ArrayOfTables(ArrayOfTables::from_iter(tables))
        }
        value => Item::Value(plain(value)?),
    })
}

fn table(value: &Value) -> Result<Table, String> {
    let mut table = Table::new();
    for (name, value) in value.as_object().ok_or("it is not a table")? {
        if value.is_null() {
            continue;
        }
        // Short tables, such as the headers of a server, stay on one line. One with a list needs
        // more room.
        let is_short = |value: &Value| {
            let fields = value.as_object();
            fields.is_some_and(|fields| {
                fields
                    .values()
                    .all(|field| !field.is_array() && !field.is_object())
            })
        };
        let item = match is_short(value) {
            true => Item::Value(plain(value)?),
            false => item(value)?,
        };
        table.insert(name, item);
    }
    Ok(table)
}

fn plain(value: &Value) -> Result<toml_edit::Value, String> {
    Ok(match value {
        Value::Null => return Err("a list cannot have an empty entry".into()),
        Value::Bool(value) => (*value).into(),
        Value::Number(number) => match (number.as_i64(), number.as_f64()) {
            (Some(number), _) => number.into(),
            (None, Some(number)) => number.into(),
            _ => return Err(format!("{number} is too large")),
        },
        Value::String(text) => text.as_str().into(),
        Value::Array(list) => {
            let mut array = Array::new();
            for value in list {
                array.push(plain(value)?);
            }
            if array.to_string().len() > MAX_LIST_LINE {
                for entry in array.iter_mut() {
                    entry.decor_mut().set_prefix("\n    ");
                }
                array.set_trailing("\n");
                array.set_trailing_comma(true);
            }
            array.into()
        }
        Value::Object(fields) => {
            let mut table = InlineTable::new();
            for (name, value) in fields.iter().filter(|(_, value)| !value.is_null()) {
                table.insert(name, plain(value)?);
            }
            table.into()
        }
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn change(text: &str, changes: &[(&str, Value)]) -> Result<String, String> {
        let home = tempfile::tempdir().unwrap();
        if !text.is_empty() {
            fs::write(home.path().join("config.toml"), text).unwrap();
        }
        let mut file = SettingsFile::read(home.path()).unwrap();
        let changes: Vec<_> = changes
            .iter()
            .map(|(path, value)| SettingChange {
                path: path.split('/').map(String::from).collect(),
                value: value.clone(),
            })
            .collect();
        file.change(&changes).map_err(|error| error.to_string())?;
        let written = fs::read_to_string(home.path().join("config.toml")).unwrap();
        assert_eq!(written, file.text);
        Ok(written)
    }

    #[test]
    fn what_the_user_wrote_stays() {
        let text = "# My settings\nmodel = \"local\"  # the fast one\n\n[agents]\n# Two slots\nmax_running = 2\n\n\
                    [permissions]\nallow = [\n    \"shell(ls)\",  # harmless\n    \"edit\",\n]\n";
        let changed = change(
            text,
            &[
                ("model", json!("big")),
                ("agents/max_running", json!(3)),
                ("agents/model", json!("small")),
                ("permissions/allow", json!(["shell(ls)", "read"])),
            ],
        );
        let expected = "# My settings\nmodel = \"big\"  # the fast one\n\n[agents]\n# Two slots\nmax_running = 3\n\
                        model = \"small\"\n\n[permissions]\nallow = [\n    \"shell(ls)\",  # harmless\n    \"read\",\n]\n";
        assert_eq!(changed.unwrap(), expected);
        let changed = change(
            text,
            &[
                ("agents/max_running", Value::Null),
                ("sandbox/network", Value::Null),
            ],
        );
        assert_eq!(
            changed.unwrap(),
            text.replace("max_running = 2\n", "")
                .replace("# Two slots\n", "")
        );
        // A comment goes away together with its entry.
        let changed = change(text, &[("permissions/allow", json!(["edit"]))]).unwrap();
        assert!(
            changed.ends_with("allow = [\n    \"edit\",\n]\n"),
            "{changed}"
        );
        // Windows line ends stay too.
        let changed = change(
            "model = 'a'\r\neffort = 'low'\r\n",
            &[("model", json!("b"))],
        )
        .unwrap();
        assert_eq!(changed, "model = \"b\"\r\neffort = 'low'\r\n");
    }

    #[test]
    fn whole_tables_are_added_and_changed() {
        let server = json!({ "program": "C:\\llama\\llama-server.exe", "args": ["-c", "4096"] });
        let model = json!({ "base_url": "http://127.0.0.1:8080", "temperature": 1, "top_p": 0.95, "server": server });
        let docs =
            json!({ "url": "https://x.example", "headers": { "Authorization": "Bearer ${T}" } });
        let text = change("", &[("models/my.model", model), ("mcp/docs", docs)]).unwrap();
        let expected = "[models.\"my.model\"]\nbase_url = \"http://127.0.0.1:8080\"\ntemperature = 1\ntop_p = 0.95\n\n\
                        [models.\"my.model\".server]\nprogram = 'C:\\llama\\llama-server.exe'\nargs = [\"-c\", \"4096\"]\n\n\
                        [mcp.docs]\nurl = \"https://x.example\"\nheaders = { Authorization = \"Bearer ${T}\" }\n";
        assert_eq!(sorted(&text), sorted(expected), "{text}");
        let hooks = json!([{ "event": "turn_end", "command": "a" }, { "event": "turn_end", "command": "c" }]);
        let before = "[[hooks]]\nevent = 'turn_end' # always\ncommand = 'a'\n";
        let text = change(before, &[("hooks", hooks)]).unwrap();
        assert!(
            text.starts_with(before) && text.contains("command = \"c\""),
            "{text}"
        );
        assert_eq!(
            change(&text, &[("hooks", json!([]))]).unwrap(),
            "hooks = []\n"
        );
    }

    fn sorted(text: &str) -> Vec<&str> {
        let mut lines: Vec<_> = text.lines().filter(|line| !line.is_empty()).collect();
        lines.sort_unstable();
        lines
    }

    #[test]
    fn mistakes_change_nothing() {
        for (path, value) in [
            ("modle", json!("a")),
            ("agents/max_running", json!("many")),
            ("permissions/deny", json!(["wirte(x)"])),
            ("mcp/x", json!({ "args": ["a"] })),
            ("models/x", json!({ "server": {} })),
            ("model/x", json!(1)),
        ] {
            assert!(change("model = 'a'\n", &[(path, value)]).is_err(), "{path}");
        }
        assert!(change("model = ", &[("model", json!("a"))]).is_err());
    }
}
