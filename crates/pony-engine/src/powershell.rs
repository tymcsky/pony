//! Finds out what a PowerShell script reads, if reading is all it can do.
//!
//! This understands a small part of the language: pipelines of a few built-in commands with the
//! options listed here, and expressions without side effects. It gives up on everything else, and
//! the permission gate then asks the user. New commands, options and methods may only be added if
//! they cannot write, start a program, use the network or read anything that is not reported.

mod user_folder;

use std::collections::HashMap;

/// Something that a script reads. Paths use `/` and are relative to the project, if they are not
/// absolute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Read {
    /// A file.
    Path(String),
    /// Only the names in a folder, or whether something is there.
    Names(String),
    /// The contents of the files in a folder.
    Contents(Files),
    /// The words of a Git command.
    Git(Vec<String>),
    /// The script goes to this folder, so it is only clear if this is the project.
    GoTo(String),
}

/// Some files in a folder, or one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Files {
    pub base: String,
    /// Whether files in subfolders count too.
    pub deep: bool,
    /// Patterns in lower case. Files with other names do not count. `None` for all files.
    pub names: Option<Vec<String>>,
}

/// What is known about the result of an expression or a command.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    /// Texts that the script contains.
    Known(Vec<String>),
    /// Text that names no file.
    Text,
    /// Objects for files and folders.
    Files(Vec<Files>),
    /// The full paths of files and folders.
    Paths(Vec<Files>),
    /// A script block, or a table of options.
    Code(Box<Value>),
    Table,
    Other,
}

struct Spec {
    /// The first name is the real one, the others are aliases.
    names: &'static [&'static str],
    /// The options that arguments without a name are for.
    positional: &'static [&'static str],
    /// More options that take a value.
    values: &'static [&'static str],
    switches: &'static [&'static str],
}

const fn spec(
    names: &'static [&'static str],
    positional: &'static [&'static str],
    values: &'static [&'static str],
    switches: &'static [&'static str],
) -> Spec {
    Spec {
        names,
        positional,
        values,
        switches,
    }
}

const COMMANDS: &[Spec] = &[
    spec(
        &["get-childitem", "gci", "ls", "dir"],
        &["path", "filter"],
        &["literalpath", "include", "exclude", "depth"],
        &["recurse", "file", "directory", "force", "name", "hidden"],
    ),
    spec(&["get-item", "gi"], &["path"], &["literalpath"], &["force"]),
    spec(
        &["get-content", "gc", "cat", "type"],
        &["path"],
        &[
            "literalpath",
            "totalcount",
            "head",
            "first",
            "tail",
            "last",
            "encoding",
            "readcount",
        ],
        &["raw", "force"],
    ),
    spec(
        &["select-string", "sls"],
        &["pattern", "path"],
        &["literalpath", "context", "encoding", "include", "exclude"],
        &[
            "simplematch",
            "casesensitive",
            "notmatch",
            "allmatches",
            "list",
            "quiet",
            "raw",
            "noemphasis",
        ],
    ),
    spec(
        &["get-filehash"],
        &["path"],
        &["literalpath", "algorithm"],
        &[],
    ),
    spec(&["test-path"], &["path"], &["literalpath", "pathtype"], &[]),
    spec(
        &["resolve-path", "rvpa"],
        &["path"],
        &["literalpath"],
        &["relative"],
    ),
    spec(
        &["set-location", "cd", "chdir", "sl"],
        &["path"],
        &["literalpath"],
        &[],
    ),
    spec(&["get-location", "pwd", "gl"], &[], &[], &[]),
    spec(&["get-date"], &[], &["format"], &[]),
    spec(
        &["where-object", "where", "?"],
        &["filterscript", "value"],
        &["property"],
        &[
            "eq",
            "ne",
            "gt",
            "ge",
            "lt",
            "le",
            "like",
            "notlike",
            "match",
            "notmatch",
            "contains",
            "notcontains",
            "in",
            "notin",
            "not",
            "ceq",
            "cne",
            "clike",
            "cmatch",
        ],
    ),
    // Without a script block it would call a method by its name, so that is checked below.
    spec(
        &["foreach-object", "foreach", "%"],
        &["process"],
        &["begin", "end"],
        &[],
    ),
    spec(
        &["select-object", "select"],
        &["property"],
        &[
            "expandproperty",
            "excludeproperty",
            "first",
            "last",
            "skip",
            "skiplast",
            "index",
        ],
        &["unique"],
    ),
    spec(
        &["sort-object", "sort"],
        &["property"],
        &["top", "bottom"],
        &["descending", "unique", "casesensitive"],
    ),
    spec(
        &["group-object", "group"],
        &["property"],
        &[],
        &["noelement", "casesensitive"],
    ),
    spec(
        &["measure-object", "measure"],
        &["property"],
        &[],
        &[
            "sum",
            "average",
            "maximum",
            "minimum",
            "line",
            "word",
            "character",
        ],
    ),
    spec(&["get-unique", "gu"], &[], &[], &["asstring"]),
    spec(
        &["format-table", "ft"],
        &["property"],
        &["groupby"],
        &["autosize", "wrap", "hidetableheaders"],
    ),
    spec(&["format-list", "fl"], &["property"], &["groupby"], &[]),
    spec(
        &["format-wide", "fw"],
        &["property"],
        &["column"],
        &["autosize"],
    ),
    spec(&["out-string"], &[], &["width"], &["stream", "nonewline"]),
    spec(&["out-null"], &[], &[], &[]),
    spec(&["convertto-json"], &[], &["depth"], &["compress"]),
    spec(&["convertfrom-json"], &[], &[], &[]),
    spec(
        &["convertto-csv"],
        &[],
        &["delimiter"],
        &["notypeinformation"],
    ),
    spec(
        &["write-output", "echo", "write"],
        &["inputobject"],
        &[],
        &[],
    ),
    spec(
        &["write-host"],
        &["object"],
        &["foregroundcolor", "backgroundcolor", "separator"],
        &["nonewline"],
    ),
    spec(&["join-path"], &["path", "childpath"], &[], &[]),
    spec(
        &["split-path"],
        &["path"],
        &[],
        &["leaf", "parent", "leafbase", "extension", "noqualifier"],
    ),
];

/// Options whose value may be a script block, or a table with some.
const CODE_OPTIONS: &[&str] = &[
    "filterscript",
    "process",
    "begin",
    "end",
    "property",
    "groupby",
];

const OPERATORS: &[&str] = &[
    "eq",
    "ne",
    "gt",
    "ge",
    "lt",
    "le",
    "like",
    "notlike",
    "match",
    "notmatch",
    "contains",
    "notcontains",
    "in",
    "notin",
    "replace",
    "split",
    "join",
    "and",
    "or",
    "xor",
    "f",
];

/// Methods that change nothing, whatever object they are called on.
const METHODS: &[&str] = &[
    "tostring",
    "substring",
    "trim",
    "trimstart",
    "trimend",
    "tolower",
    "toupper",
    "tolowerinvariant",
    "toupperinvariant",
    "startswith",
    "endswith",
    "contains",
    "indexof",
    "lastindexof",
    "padleft",
    "padright",
    "split",
    "equals",
    "adddays",
    "addhours",
    "addminutes",
];

const MAX_DEPTH: usize = 40;

/// Everything the script reads, or `None` if it could do more than that. `user_folder` is what
/// `$env:USERPROFILE` and `~` stand for. Without it, scripts that use them are not understood.
pub fn reads(script: &str, user_folder: Option<&str>) -> Option<Vec<Read>> {
    let script = script.replace("\r\n", "\n");
    if script.contains(|c: char| c.is_control() && c != '\n' && c != '\t') {
        return None;
    }
    let mut parser = Parser {
        rest: &script,
        user_folder,
        item: Value::Other,
        block_item: Value::Other,
        variables: HashMap::new(),
        reads: Vec::new(),
        depth: 0,
        statements: 0,
    };
    parser.statements(None)?;
    // An empty script is not worth a rule.
    (parser.statements > 0).then_some(parser.reads)
}

struct Parser<'a> {
    rest: &'a str,
    user_folder: Option<&'a str>,
    /// What `$_` is.
    item: Value,
    /// What `$_` is in the script blocks of the current command.
    block_item: Value,
    /// Each variable is set at only one place, so its value is clear.
    variables: HashMap<String, Value>,
    reads: Vec<Read>,
    depth: usize,
    statements: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<char> {
        self.rest.chars().next()
    }

    fn eat(&mut self, text: &str) -> bool {
        match self.rest.strip_prefix(text) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn expect(&mut self, text: &str) -> Option<()> {
        self.eat(text).then_some(())
    }

    fn take(&mut self, allowed: impl Fn(char) -> bool) -> &'a str {
        let end = self.rest.find(|c| !allowed(c)).unwrap_or(self.rest.len());
        let (taken, rest) = self.rest.split_at(end);
        self.rest = rest;
        taken
    }

    /// Spaces, comments, and line breaks that do not count.
    fn space(&mut self) {
        loop {
            self.take(|c| c == ' ' || c == '\t');
            if self.eat("`\n") {
                continue;
            }
            let is_comment = self.rest.starts_with('#');
            // This one is an instruction.
            if is_comment && !self.rest.to_lowercase().starts_with("#requires") {
                self.take(|c| c != '\n');
            }
            return;
        }
    }

    fn space_and_lines(&mut self) {
        loop {
            self.space();
            if !self.eat("\n") {
                return;
            }
        }
    }

    /// A word such as a name, in lower case.
    fn name(&mut self) -> Option<String> {
        let name = self.take(|c| c.is_ascii_alphanumeric() || c == '_');
        (!name.is_empty()).then(|| name.to_lowercase())
    }

    fn keyword(&mut self, word: &str) -> bool {
        let is_word = self
            .rest
            .get(..word.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(word))
            && self.rest[word.len()..]
                .trim_start_matches([' ', '\t'])
                .starts_with(['(', '{']);
        if is_word {
            self.rest = &self.rest[word.len()..];
        }
        is_word
    }

    /// Statements up to `end`, which is taken too. The value is that of a single statement.
    fn statements(&mut self, end: Option<&str>) -> Option<Value> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        let mut values = Vec::new();
        loop {
            self.space_and_lines();
            while self.eat(";") {
                self.space_and_lines();
            }
            let at_end = match end {
                Some(end) => self.eat(end),
                None => self.rest.is_empty(),
            };
            if at_end {
                break;
            }
            values.push(self.statement()?);
            self.statements += 1;
            self.space();
            let more = self.rest.is_empty()
                || self.rest.starts_with([';', '\n'])
                || self.eat("&&")
                || self.eat("||")
                || end.is_some_and(|end| self.rest.starts_with(end));
            if !more {
                return None;
            }
        }
        self.depth -= 1;
        match values.len() {
            1 => values.pop(),
            _ => Some(Value::Other),
        }
    }

    fn block(&mut self) -> Option<Value> {
        self.space_and_lines();
        self.expect("{")?;
        self.statements(Some("}"))
    }

    fn statement(&mut self) -> Option<Value> {
        if self.keyword("if") {
            loop {
                self.space();
                self.expect("(")?;
                self.statements(Some(")"))?;
                self.block()?;
                let after = self.rest;
                self.space_and_lines();
                if self.keyword("elseif") {
                    continue;
                }
                if self.keyword("else") {
                    self.block()?;
                } else {
                    self.rest = after;
                }
                // An `if` ends its line without a separator.
                return self.end_of_block();
            }
        }
        if self
            .rest
            .get(..7)
            .is_some_and(|w| w.eq_ignore_ascii_case("foreach"))
        {
            let before = self.rest;
            if self.keyword("foreach") {
                self.space();
                self.expect("(")?;
                self.space();
                self.expect("$")?;
                let name = self.name()?;
                self.space();
                let word = self.name()?;
                if word != "in" {
                    return None;
                }
                self.space();
                let value = self.pipeline()?;
                self.space_and_lines();
                self.expect(")")?;
                self.set(name, value)?;
                self.block()?;
                return self.end_of_block();
            }
            self.rest = before;
        }
        if let Some(rest) = self.rest.strip_prefix('$') {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let after = rest[end..].trim_start_matches([' ', '\t']);
            if let Some(after) = after.strip_prefix('=') {
                let name = rest[..end].to_lowercase();
                self.rest = after;
                self.space_and_lines();
                let value = self.pipeline()?;
                self.set(name, value)?;
                return Some(Value::Other);
            }
        }
        self.pipeline()
    }

    /// Nothing may follow a block in its line, because this would not see what it means.
    fn end_of_block(&mut self) -> Option<Value> {
        self.space();
        let ends = self.rest.is_empty() || self.rest.starts_with(['\n', ';', '}', ')']);
        ends.then_some(Value::Other)
    }

    fn set(&mut self, name: String, value: Value) -> Option<()> {
        // PowerShell gives some variables a meaning, such as default options for commands.
        const SPECIAL: &[&str] = &[
            "_",
            "input",
            "args",
            "this",
            "home",
            "pwd",
            "host",
            "error",
            "matches",
            "profile",
            "ofs",
            "outputencoding",
            "executioncontext",
            "true",
            "false",
            "null",
            "foreach",
            "switch",
            "event",
            "sender",
            "nestedpromptlevel",
            "stacktrace",
            "shellid",
            "is",
        ];
        let special = name.is_empty()
            || SPECIAL.contains(&name.as_str())
            || name.starts_with("ps")
            || name.starts_with("maximum")
            || name.ends_with("preference")
            || name.starts_with("log");
        if special || self.variables.contains_key(&name) {
            return None;
        }
        self.variables.insert(name, value);
        Some(())
    }

    fn pipeline(&mut self) -> Option<Value> {
        let first = self.peek()?;
        let is_expression = first.is_ascii_digit()
            || matches!(first, '$' | '(' | '\'' | '"' | '[' | '@' | '!' | '-');
        let mut value = match is_expression {
            true => self.expression()?,
            false => self.command(None)?,
        };
        loop {
            self.space();
            if self.rest.starts_with("||") || !self.eat("|") {
                return Some(value);
            }
            self.space_and_lines();
            value = self.command(Some(value))?;
        }
    }

    fn expression(&mut self) -> Option<Value> {
        let mut value = self.operand()?;
        loop {
            self.space();
            let operator = self.binary_operator()?;
            if !operator {
                return Some(value);
            }
            self.space_and_lines();
            self.operand()?;
            // Operators can also pick some of several objects.
            value = Value::Other;
        }
    }

    /// `None` if there is something that only looks like an operator.
    fn binary_operator(&mut self) -> Option<bool> {
        if self.harmless_redirect() {
            return self.binary_operator();
        }
        if let Some(rest) = self.rest.strip_prefix('-')
            && rest.starts_with(|c: char| c.is_ascii_alphabetic())
        {
            self.rest = rest;
            let name = self.name()?;
            let plain = OPERATORS.contains(&name.as_str());
            let with_case = name.strip_prefix(['c', 'i']);
            let known = plain || with_case.is_some_and(|name| OPERATORS.contains(&name));
            return known.then_some(true);
        }
        for operator in ["++", "--", "+=", "-=", "*=", "/=", "%="] {
            if self.rest.starts_with(operator) {
                return None;
            }
        }
        let operators = ["..", "+", "-", "*", "/", "%", ","];
        Some(operators.iter().any(|operator| self.eat(operator)))
    }

    fn operand(&mut self) -> Option<Value> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        self.space();
        let first = self.peek()?;
        let value = if first == '!' {
            self.eat("!");
            self.operand()?;
            Value::Other
        } else if first == '-' {
            self.eat("-");
            if self.peek()?.is_ascii_alphabetic() {
                let name = self.name()?;
                if !["not", "join", "split"].contains(&name.as_str()) {
                    return None;
                }
            } else if !self.peek()?.is_ascii_digit() {
                return None;
            }
            self.operand()?;
            Value::Other
        } else if first.is_ascii_digit() {
            self.number()?;
            Value::Other
        } else if first == '[' {
            self.type_name()?
        } else {
            let primary = self.primary()?;
            self.members(primary)?
        };
        self.depth -= 1;
        Some(value)
    }

    fn number(&mut self) -> Option<()> {
        self.take(|c| c.is_ascii_digit());
        if self.rest.starts_with('.') && self.rest[1..].starts_with(|c: char| c.is_ascii_digit()) {
            self.eat(".");
            self.take(|c| c.is_ascii_digit());
        }
        let unit = self.take(|c| c.is_ascii_alphanumeric()).to_lowercase();
        ["", "kb", "mb", "gb", "tb"]
            .contains(&unit.as_str())
            .then_some(())
    }

    /// `[math]::Round(1.5)` or `[int]$x`.
    fn type_name(&mut self) -> Option<Value> {
        self.expect("[")?;
        let name = self.name()?;
        self.expect("]")?;
        if self.eat("::") {
            let method = self.name()?;
            let known = match name.as_str() {
                "math" => true,
                "string" => {
                    ["join", "isnullorempty", "isnullorwhitespace"].contains(&method.as_str())
                }
                _ => false,
            };
            if !known {
                return None;
            }
            if self.eat("(") {
                self.arguments()?;
            }
            return self.members(Value::Other);
        }
        if !["int", "long", "double", "string"].contains(&name.as_str()) {
            return None;
        }
        self.operand()?;
        Some(Value::Other)
    }

    /// What stands before a dot or an index.
    fn primary(&mut self) -> Option<Value> {
        match self.peek()? {
            '\'' => self.single_quoted().map(|text| Value::Known(vec![text])),
            '"' => self.double_quoted(),
            '$' if self.eat("$(") => self.statements(Some(")")),
            '$' => self.variable(),
            '(' => {
                self.eat("(");
                self.statements(Some(")"))
            }
            '@' if self.eat("@(") => self.statements(Some(")")),
            _ => None,
        }
    }

    fn variable(&mut self) -> Option<Value> {
        if let Some(folder) = self.user_folder() {
            return Some(Value::Known(vec![folder.into()]));
        }
        self.expect("$")?;
        let name = self.name()?;
        // `$env:NAME` can hold a secret, and `$x++` changes something.
        if self.rest.starts_with(':') || self.rest.starts_with("++") || self.rest.starts_with("--")
        {
            return None;
        }
        match name.as_str() {
            "_" | "psitem" => Some(self.item.clone()),
            "true" | "false" | "null" | "pwd" | "home" | "matches" | "psversiontable" => {
                Some(Value::Other)
            }
            name => self.variables.get(name).cloned(),
        }
    }

    fn members(&mut self, mut value: Value) -> Option<Value> {
        loop {
            if self.eat("[") {
                self.space();
                self.expression()?;
                self.space();
                self.expect("]")?;
                if let Value::Known(_) | Value::Text = value {
                    value = Value::Other;
                }
                continue;
            }
            let is_member = self
                .rest
                .strip_prefix('.')
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphabetic()));
            if !is_member {
                // `::` calls a method of a type, and `.` with something else a computed one.
                let odd = self.rest.starts_with("::")
                    || (self.rest.starts_with('.') && !self.rest.starts_with(".."));
                return (!odd).then_some(value);
            }
            self.eat(".");
            let name = self.name()?;
            let is_text = matches!(value, Value::Known(_) | Value::Text | Value::Paths(_));
            value = if self.eat("(") {
                self.arguments()?;
                // Files have a method `Replace` too, which overwrites another file.
                let known = METHODS.contains(&name.as_str()) || (is_text && name == "replace");
                if !known {
                    return None;
                }
                match is_text {
                    true => Value::Text,
                    false => Value::Other,
                }
            } else {
                property(value, &name)
            };
        }
    }

    fn arguments(&mut self) -> Option<()> {
        self.space_and_lines();
        if self.eat(")") {
            return Some(());
        }
        // A comma is an operator here, so this takes all of them.
        self.expression()?;
        self.space_and_lines();
        self.expect(")")
    }

    fn single_quoted(&mut self) -> Option<String> {
        self.expect("'")?;
        let mut text = String::new();
        loop {
            text.push_str(self.take(|c| !is_single_quote(c)));
            // Typographic quotes also end the text.
            self.expect("'")?;
            if !self.eat("'") {
                return (!self.rest.starts_with(is_single_quote)).then_some(text);
            }
            text.push('\'');
        }
    }

    fn double_quoted(&mut self) -> Option<Value> {
        self.expect("\"")?;
        let mut text = String::new();
        let mut is_known = true;
        loop {
            text.push_str(self.take(|c| c != '$' && c != '`' && !is_double_quote(c)));
            if self.eat("\"") {
                if self.eat("\"") {
                    text.push('"');
                    continue;
                }
                if self.rest.starts_with(is_double_quote) {
                    return None;
                }
                return Some(match is_known {
                    true => Value::Known(vec![text]),
                    false => Value::Text,
                });
            }
            if self.eat("`") {
                // Only escapes that mean the same in all versions.
                let escaped = self.peek().filter(|c| "tnr0`\"$".contains(*c))?;
                self.rest = &self.rest[1..];
                text.push(escaped);
                is_known = false;
            } else if self.rest.starts_with("$(") {
                self.eat("$(");
                self.statements(Some(")"))?;
                is_known = false;
            } else if let Some(folder) = self.user_folder() {
                text.push_str(folder);
            } else if self.rest.starts_with('$') {
                self.variable()?;
                is_known = false;
            } else {
                return None;
            }
        }
    }

    /// Skips a redirection that writes no file.
    fn harmless_redirect(&mut self) -> bool {
        for target in [
            "2>&1", "2>$null", "*>$null", ">$null", "2> $null", "> $null",
        ] {
            if let Some(after) = self.rest.strip_prefix(target)
                && (after.is_empty() || after.starts_with([' ', '\t', '\n', ';', '|', ')', '}']))
            {
                self.rest = after;
                return true;
            }
        }
        false
    }

    /// One value of a command's argument, without the commas between several.
    fn argument(&mut self, is_git: bool) -> Option<Value> {
        let value = match self.peek()? {
            '{' => {
                let value = self.with_block_item(Self::block)?;
                Value::Code(Box::new(value))
            }
            '@' if self.eat("@{") => {
                self.with_block_item(Self::table)?;
                Value::Table
            }
            '$' if let Some(path) = self.path_in_user_folder(is_git) => Value::Known(vec![path]),
            '\'' | '"' | '$' | '(' | '@' => {
                let primary = self.primary()?;
                self.members(primary)?
            }
            _ => {
                let mut word = self.bare_word(is_git)?;
                if is_git && self.rest.starts_with('\'') {
                    word.push_str(&self.single_quoted()?);
                }
                Value::Known(vec![word])
            }
        };
        let ends = self.rest.is_empty()
            || self
                .rest
                .starts_with([' ', '\t', '\n', ';', '|', ')', '}', ',']);
        ends.then_some(value)
    }

    fn with_block_item<T>(&mut self, parse: impl Fn(&mut Self) -> Option<T>) -> Option<T> {
        let outer = std::mem::replace(&mut self.item, self.block_item.clone());
        let parsed = parse(self);
        self.item = outer;
        parsed
    }

    fn bare_word(&mut self, is_git: bool) -> Option<String> {
        let tilde = if !is_git && self.eat("~") { "~" } else { "" };
        let word = self.take(|c| {
            c.is_ascii_alphanumeric() || "_-./\\:*?+=^%!".contains(c) || (is_git && c == '~')
        });
        let word = format!("{tilde}{word}");
        (!word.is_empty() && !word.contains("--%")).then_some(word)
    }

    /// The inside of `@{Name='x'; Expression={...}}`.
    fn table(&mut self) -> Option<()> {
        loop {
            self.space_and_lines();
            if self.eat(";") {
                continue;
            }
            if self.eat("}") {
                return Some(());
            }
            self.name()?;
            self.space();
            self.expect("=")?;
            self.space_and_lines();
            match self.peek()? {
                '{' => self.block()?,
                _ => self.expression()?,
            };
            self.space();
            if !self.rest.starts_with(['\n', ';', '}']) {
                return None;
            }
        }
    }

    fn command(&mut self, input: Option<Value>) -> Option<Value> {
        let word = self.take(|c| c.is_ascii_alphanumeric() || "-%?".contains(c));
        let name = word.to_lowercase();
        if !(self.rest.is_empty()
            || self
                .rest
                .starts_with([' ', '\t', '\n', ';', '|', ')', '}', '{']))
        {
            return None;
        }
        if name == "git" {
            return self.git();
        }
        let spec = COMMANDS.iter().find(|s| s.names.contains(&&*name))?;
        // These are programs, and no aliases, where PowerShell does not run on Windows.
        if ["sort", "write"].contains(&&*name) && !cfg!(any(windows, test)) {
            return None;
        }
        let item = input.as_ref().unwrap_or(&self.item).clone();
        let outer = std::mem::replace(&mut self.block_item, item);
        let options = self.options(spec)?;
        self.block_item = outer;
        self.run(spec.names[0], input, options)
    }

    fn git(&mut self) -> Option<Value> {
        let mut words = vec!["git".to_owned()];
        loop {
            self.space();
            if self.harmless_redirect() {
                continue;
            }
            if self.is_end_of_command() {
                self.reads.push(Read::Git(words));
                return Some(Value::Text);
            }
            // A comma would make one argument of several.
            let Value::Known(mut word) = self.argument(true)? else {
                return None;
            };
            if word.len() != 1 || self.rest.starts_with(',') {
                return None;
            }
            words.append(&mut word);
        }
    }

    fn is_end_of_command(&self) -> bool {
        self.rest.is_empty()
            || self.rest.starts_with(['\n', ';', '|', ')', '}'])
            || self.rest.starts_with("&&")
    }

    fn options(&mut self, spec: &Spec) -> Option<HashMap<&'static str, Value>> {
        let mut options = HashMap::new();
        let mut unnamed = Vec::new();
        loop {
            self.space();
            if self.harmless_redirect() {
                continue;
            }
            if self.is_end_of_command() {
                break;
            }
            let mut name = None;
            if let Some(rest) = self.rest.strip_prefix('-')
                && !rest.starts_with(|c: char| c.is_ascii_digit())
            {
                self.rest = rest;
                let option = self.name()?;
                if !(self.is_end_of_command() || self.rest.starts_with([' ', '\t'])) {
                    return None;
                }
                self.space();
                if ["erroraction", "ea"].contains(&option.as_str()) {
                    self.argument(false)?;
                    continue;
                }
                let is_known = |list: &'static [&'static str]| {
                    list.iter().copied().find(|known| *known == option)
                };
                if let Some(switch) = is_known(spec.switches) {
                    options.insert(switch, Value::Other);
                    continue;
                }
                name = Some(is_known(spec.positional).or(is_known(spec.values))?);
            }
            let value = self.list()?;
            match name {
                Some(name) => {
                    if options.insert(name, value).is_some() {
                        return None;
                    }
                }
                None => unnamed.push(value),
            }
        }
        // Arguments without a name take the places that are left.
        let mut places = spec.positional.iter().copied();
        for value in unnamed {
            let place = places.find(|place| !options.contains_key(place))?;
            options.insert(place, value);
        }
        let is_code = |value: &Value| matches!(value, Value::Code(_) | Value::Table);
        let misplaced = options
            .iter()
            .any(|(name, value)| is_code(value) && !CODE_OPTIONS.contains(name));
        (!misplaced).then_some(options)
    }

    /// One argument, or several with commas.
    fn list(&mut self) -> Option<Value> {
        let mut value = self.argument(false)?;
        loop {
            let after = self.rest;
            self.space();
            if !self.eat(",") {
                self.rest = after;
                return Some(value);
            }
            self.space_and_lines();
            value = match (value, self.argument(false)?) {
                (Value::Known(mut all), Value::Known(more)) => {
                    all.extend(more);
                    Value::Known(all)
                }
                // Only commands that take tables take a list with one.
                (Value::Code(_) | Value::Table, _) | (_, Value::Code(_) | Value::Table) => {
                    Value::Table
                }
                _ => Value::Other,
            };
        }
    }

    /// Notes what a command reads, and says what it returns.
    fn run(
        &mut self,
        name: &str,
        input: Option<Value>,
        mut options: HashMap<&'static str, Value>,
    ) -> Option<Value> {
        let has = |options: &HashMap<_, _>, names: &[&str]| {
            names.iter().any(|name| options.contains_key(name))
        };
        match name {
            "get-childitem" | "get-item" => {
                if input.is_some() {
                    return None;
                }
                let paths = known_path(&mut options, name == "get-childitem")?;
                let deep = has(&options, &["recurse", "depth"]);
                let filter = options.remove("filter").or(options.remove("include"));
                let names = match filter {
                    // Windows also compares some patterns with short names, so `*.htm` finds
                    // `x.html`.
                    Some(Value::Known(names)) => Some(names.iter().map(|n| pattern(n)).collect()),
                    _ => None,
                };
                let mut found = Vec::new();
                for path in paths {
                    let mut files = self.files(&path)?;
                    self.reads.push(Read::Names(files.base.clone()));
                    if name == "get-childitem" {
                        // A wildcard also finds folders, and then the files in them are listed.
                        files.deep |= deep || files.names.is_some();
                        files.names.clone_from(&names);
                    }
                    found.push(files);
                }
                Some(match options.contains_key("name") {
                    true => Value::Other,
                    false => Value::Files(found),
                })
            }
            "test-path" | "resolve-path" => {
                if input.is_some() {
                    return None;
                }
                for path in known_path(&mut options, false)? {
                    self.reads.push(Read::Names(self.files(&path)?.base));
                }
                Some(Value::Other)
            }
            "set-location" => {
                let paths = known_path(&mut options, false)?;
                let [path] = paths.as_slice() else {
                    return None;
                };
                let files = self.files(path)?;
                if input.is_some() || files.names.is_some() {
                    return None;
                }
                self.reads.push(Read::GoTo(files.base));
                Some(Value::Other)
            }
            "get-content" | "get-filehash" | "select-string" => {
                let search = name == "select-string";
                let path = options.remove("path").or(options.remove("literalpath"));
                match (path, input) {
                    (Some(path), None) => self.read_contents(path)?,
                    // The text itself is searched.
                    (None, Some(Value::Known(_) | Value::Text | Value::Paths(_))) if search => {}
                    (None, Some(input @ (Value::Files(_) | Value::Known(_) | Value::Paths(_)))) => {
                        self.read_contents(match input {
                            Value::Files(files) => Value::Paths(files),
                            input => input,
                        })?;
                    }
                    _ => return None,
                }
                Some(match name {
                    "get-content" => Value::Text,
                    _ => Value::Other,
                })
            }
            "foreach-object" => {
                let is_code = |value: &Value| matches!(value, Value::Code(_));
                if !options.contains_key("process") || !options.values().all(is_code) {
                    return None;
                }
                match (options.len(), options.remove("process")) {
                    (1, Some(Value::Code(value))) => Some(*value),
                    _ => Some(Value::Other),
                }
            }
            "select-object" => {
                if let Some(Value::Known(names)) = options.get("expandproperty")
                    && !options.contains_key("property")
                    && let [name] = names.as_slice()
                {
                    return Some(property(input?, &name.to_lowercase()));
                }
                let changes = ["property", "expandproperty", "excludeproperty"];
                match has(&options, &changes) {
                    true => Some(Value::Other),
                    false => input,
                }
            }
            "where-object" | "sort-object" | "get-unique" => input,
            "write-output" => match input {
                Some(_) => Some(Value::Other),
                None => options.remove("inputobject"),
            },
            "out-string" | "convertto-json" | "convertto-csv" => Some(Value::Text),
            _ => Some(Value::Other),
        }
    }

    fn read_contents(&mut self, value: Value) -> Option<()> {
        match value {
            Value::Known(paths) => {
                for path in paths {
                    let files = self.files(&path)?;
                    self.reads.push(match files.names {
                        Some(_) => Read::Contents(files),
                        None => Read::Path(files.base),
                    });
                }
            }
            Value::Paths(all) => self.reads.extend(all.into_iter().map(Read::Contents)),
            _ => return None,
        }
        Some(())
    }
}

/// The paths that a command names.
fn known_path(options: &mut HashMap<&str, Value>, optional: bool) -> Option<Vec<String>> {
    match options.remove("path").or(options.remove("literalpath")) {
        Some(Value::Known(paths)) => Some(paths),
        None if optional => Some(vec![".".into()]),
        _ => None,
    }
}

fn property(value: Value, name: &str) -> Value {
    match (value, name) {
        (Value::Files(files), "fullname") => Value::Paths(files),
        (Value::Files(_), "name" | "basename" | "extension" | "directoryname") => Value::Text,
        _ => Value::Other,
    }
}

/// A pattern that finds at least the files that `name` finds.
fn pattern(name: &str) -> String {
    if name.contains(['[']) {
        return "*".into();
    }
    // `?` can stand for nothing, and `*.*` also finds names without a dot.
    let name = name.to_lowercase().replace('?', "*").replace(".*", "*");
    let mut pattern = name.trim_end_matches(['.', ' ']).to_owned();
    pattern.push('*');
    pattern
}

/// What a path stands for. It can have wildcards.
fn files(path: &str) -> Option<Files> {
    let path = path.replace('\\', "/");
    // `env:` and `HKCU:` are no files, and `C:x` depends on an earlier folder.
    let is_drive = |c: char| c.is_ascii_alphabetic();
    let below_drive = match path
        .strip_prefix(is_drive)
        .and_then(|p| p.strip_prefix(':'))
    {
        Some(rest) => rest.starts_with('/').then_some(rest)?,
        None => &path,
    };
    let odd = path.is_empty()
        || path.starts_with(['~', '-'])
        || path.starts_with("//")
        || below_drive.contains([':', '[', ']', '`', '\0', '\n']);
    if odd {
        return None;
    }
    let Some(wildcard) = path.find(['*', '?']) else {
        return Some(Files {
            base: path,
            deep: false,
            names: None,
        });
    };
    let base = match path[..wildcard].rfind('/') {
        Some(0) => "/",
        // The slash stays, because `C:` alone is something else.
        Some(end) => &path[..=end],
        None => ".",
    };
    // After a wildcard, `..` could lead anywhere.
    if path[wildcard..].split('/').any(|part| part == "..") {
        return None;
    }
    let (_, last) = path.rsplit_once('/').unwrap_or(("", &path));
    Some(Files {
        base: base.into(),
        deep: path[wildcard..].contains('/'),
        names: Some(vec![pattern(last)]),
    })
}

fn is_single_quote(c: char) -> bool {
    matches!(c, '\'' | '\u{2018}'..='\u{201b}')
}

fn is_double_quote(c: char) -> bool {
    matches!(c, '"' | '\u{201c}'..='\u{201e}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reads(script: &str) -> Option<Vec<Read>> {
        super::reads(script, None)
    }

    fn path(path: &str) -> Read {
        Read::Path(path.into())
    }

    fn contents(base: &str, deep: bool, names: Option<&str>) -> Read {
        Read::Contents(Files {
            base: base.into(),
            deep,
            names: names.map(|name| vec![name.into()]),
        })
    }

    #[test]
    fn listing_and_filtering_only_reads() {
        for script in [
            r"Get-ChildItem -Recurse -File crates | Where-Object { $_.FullName -notmatch '\\target\\' } | Select-Object -ExpandProperty FullName",
            r#"gci crates -Recurse -Filter "*.rs" | ? { $_.Length -gt 10KB -and $_.Name -ne 'x' } | sort Length -Descending | select -First 5 Name, Length"#,
            "Get-ChildItem crates | Where-Object Name -like '*.rs' | Format-Table Name,Length -AutoSize",
            "Get-ChildItem crates | Select-Object Name, @{Name='KB'; Expression={[math]::Round($_.Length / 1KB, 1)}} | ft",
            "Get-ChildItem crates -Recurse |\n  ForEach-Object { \"$($_.Name): $($_.Length)\" }\n",
            "(Get-ChildItem crates -Recurse -File).Count",
            "# how many\n$files = Get-ChildItem crates; $files.Count",
            "foreach ($f in Get-ChildItem crates) { if ($f.PSIsContainer) { $f.Name } else { $f.FullName.Replace('a', 'b') } }",
            "ls crates -ErrorAction SilentlyContinue 2>$null | measure | % { $_.Count }",
        ] {
            let names = Read::Names("crates".into());
            assert_eq!(reads(script), Some(vec![names]), "{script}");
        }
    }

    #[test]
    fn files_that_are_read_are_reported() {
        for (script, read) in [
            (r"Get-Content src\a.rs -TotalCount 20", path("src/a.rs")),
            ("(gc src/a.rs)[0..5]", path("src/a.rs")),
            (
                "Get-Content 'C:\\x\\a b.rs' | Select-Object -Skip 5 -First 10",
                path("C:/x/a b.rs"),
            ),
            (
                "Select-String -Path src\\*.rs -Pattern 'fn \\w+' | % { $_.Line.Trim() }",
                contents("src/", false, Some("*.rs*")),
            ),
            (
                "sls foo crates/*/src/*.rs",
                contents("crates/", true, Some("*.rs*")),
            ),
            ("$p = 'a.txt'; cat $p", path("a.txt")),
        ] {
            assert_eq!(reads(script), Some(vec![read]), "{script}");
        }
        for (script, names) in [
            (
                "Get-ChildItem src -Recurse -Filter *.rs | Select-String 'x'",
                Some("*.rs*"),
            ),
            (
                "ls src -Recurse -Include *.rs | % { gc $_.FullName }",
                Some("*.rs*"),
            ),
            (
                "$all = ls src -Recurse | sort Name; foreach ($f in $all) { gc $f.FullName }",
                None,
            ),
            ("ls src/* | gc", None),
            ("ls src -Recurse -Include '[.]env' | gc", Some("*")),
        ] {
            let base = if script.contains("src/*") {
                "src/"
            } else {
                "src"
            };
            let expected = vec![Read::Names(base.into()), contents(base, true, names)];
            assert_eq!(reads(script), Some(expected), "{script}");
        }
        assert_eq!(
            reads("cd C:\\x; git log --format='%h %s' HEAD~2 | select -First 3").unwrap(),
            [
                Read::GoTo("C:/x".into()),
                Read::Git(
                    ["git", "log", "--format=%h %s", "HEAD~2"]
                        .map(String::from)
                        .into()
                ),
            ]
        );
    }

    #[test]
    fn everything_else_is_refused() {
        for script in [
            "",
            "Remove-Item x",
            "ls | Remove-Item",
            "ls | ForEach-Object Delete",
            "ls | % { $_.Delete() }",
            "ls | % { $_.Replace('a', 'b') }",
            "ls | select @{n='Name';e={$_}} | % { $_.Name.Replace('a', 'b') }",
            "ls | ? { Remove-Item $_.FullName }",
            "ls | ? { $_.Name = 'x' }",
            "ls | select @{n='x';e={rm $_}}",
            "ls | select @{n='FullName';e={'C:\\secret'}} | % { gc $_.FullName }",
            "ls | select @{n='Path';e={'C:\\secret'}} | gc",
            "ls | % { gc $_ }",
            "ls | % { 'a' | echo $_ } | gc",
            "ls | select -ExpandProperty X | gc",
            "ls | % { & $_.FullName }",
            "ls | % { . $_.FullName }",
            "ls | sort { rm x }",
            "\"$(rm x)\"",
            "gc (rm x)",
            "gc \"$home\\x\"",
            "gc env:SECRET",
            "gc C:x",
            "gc ~/x",
            "gc x*/../y",
            "gc \\\\server\\x",
            "gc x > y",
            "gc x >> y",
            "gc x | Out-File y",
            "gc x | Set-Content y",
            "gc x -OutVariable PSDefaultParameterValues",
            "gc x -Wait",
            "gc x &",
            "& gc x",
            "gc x; notepad",
            "gc x && cargo test",
            "gc x || cargo test",
            "$env:SECRET",
            "\"$env:SECRET\"",
            "${env:SECRET}",
            "$env:PATH = 'x'",
            "$PSDefaultParameterValues = @{}",
            "$ErrorActionPreference = 'Stop'",
            "$x = 'a'; $x = 'b'; gc $x",
            "$x = 'a'; $x += 'b'; gc $x",
            "gc $x; $x = 'a'",
            "$x.y = 1",
            "$x++",
            "[IO.File]::Delete('x')",
            "[System.IO.File]::ReadAllText('x')",
            "[scriptblock]::Create('rm x')",
            "(ls x).GetType().Assembly",
            "$_.PSObject.Methods['x'].Invoke()",
            "Invoke-Expression 'ls'",
            "iex 'ls'",
            "Invoke-WebRequest http://x",
            "Start-Process x",
            "powershell -c ls",
            "git --% x",
            "git log \"$(rm x)\"",
            "ls @args",
            "'a' -replace 'a', { rm x }",
            "Split-Path x -Resolve",
            "ls -Recurse:$x",
            "function ls { rm x }; ls",
            "ls \u{2018}a\u{2019}; rm x",
            "echo 'a\u{2019}; rm x; echo \u{2018}b'",
            "ls <# x #> y",
            "ls\rrm x",
            "ls\n| rm",
            "ls`\nm",
            "ls -ea Stop#> x",
            "if ($true) { rm x }",
            "if ($true) { ls } rm x",
            "foreach ($f in ls) { rm $f }",
            "while ($true) { ls }",
            "#requires -Modules x\nls",
            "echo 'open",
        ] {
            assert_eq!(reads(script), None, "{script}");
        }
        assert_eq!(reads(&"(".repeat(100_000)), None);
        assert_eq!(reads(&"!".repeat(100_000)), None);
    }
}
