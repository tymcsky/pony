//! Tries the examples that a person gives in a request, such as `add(1, 2)` has to give `3`. A small model believes
//! that its code does what it should, and this shows whether it does.

mod found;
mod literal;
mod lost;
mod other_values;
mod script;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use tokio_util::sync::CancellationToken;

pub use self::{
    found::{Example, all as in_request},
    lost::Original,
    other_values::{Former, others},
};
use crate::{
    ToolContext,
    aside::run_aside,
    imports::{is_python, is_script, only_file_with},
    paths,
    steps::follow_into,
};

const MAX_TIME: Duration = Duration::from_secs(30);

/// What an example gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tried {
    pub example: Example,
    /// What it did instead, such as `gives 4`. `None` if it was right.
    pub wrong: Option<String>,
}

/// A program that tries examples.
pub struct Program {
    pub command: &'static str,
    input: String,
    examples: Vec<Example>,
}

impl Program {
    /// `None` if the project has none of the functions yet, or if it is not clear which ones are meant.
    pub fn new(root: &Path, examples: &[Example]) -> Option<Self> {
        let places = examples.iter().filter_map(|example| {
            let file = only_file_with(root, &example.name)?;
            Some((file, example.clone()))
        });
        let places: Vec<(PathBuf, Example)> = places.collect();
        let is_in_python = is_python(&places.first()?.0);
        // One program is in one language.
        let named = places.into_iter().filter_map(|(file, example)| {
            let name = paths::display(root, &file).replace('\\', "/");
            let name = match is_in_python {
                true => module(&name),
                false => is_script(&file).then(|| format!("./{name}")),
            };
            Some((name?, example))
        });
        let named: Vec<_> = named.collect();
        if named.is_empty() {
            return None;
        }
        let (command, input) = match is_in_python {
            true if cfg!(windows) => ("python -", script::python(&named)),
            true => ("python3 -", script::python(&named)),
            false => ("node --input-type=module -", script::javascript(&named)),
        };
        Some(Program {
            command,
            input,
            examples: named.into_iter().map(|(_, example)| example).collect(),
        })
    }

    /// Without those that could not be tried, for example because the file cannot be loaded.
    pub async fn run(self, context: &ToolContext, cancel: CancellationToken) -> Vec<Tried> {
        let input = Some(self.input);
        let Ok(output) = run_aside(context, self.command, input, MAX_TIME, cancel).await else {
            return Vec::new();
        };
        let output = output.await.unwrap_or_default();
        let tried = output.lines().filter_map(|line| {
            let line = line.strip_prefix(script::MARK)?.trim_start();
            let (index, result) = line.split_once(' ')?;
            let example = self.examples.get(index.parse::<usize>().ok()?)?;
            Some(Tried {
                example: example.clone(),
                wrong: (result != "ok").then(|| result.chars().take(300).collect()),
            })
        });
        tried.collect()
    }
}

/// The lines of the project that run for an example, with their values.
pub async fn steps(
    context: &ToolContext,
    example: &Example,
    cancel: CancellationToken,
) -> Option<String> {
    let program = Program::new(&context.root, std::slice::from_ref(example))?;
    let file = only_file_with(&context.root, &example.name)?;
    let (program, function) = ((program.command, program.input), (&*file, &*example.name));
    follow_into(context, program, function, MAX_TIME, cancel).await
}

/// How Python names a file. `None` if it cannot.
fn module(file: &str) -> Option<String> {
    let name = file.strip_suffix(".py")?;
    let name = name.strip_prefix("src/").unwrap_or(name);
    let name = name.strip_suffix("/__init__").unwrap_or(name);
    let is_name = |part: &str| {
        !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    name.split('/').all(is_name).then(|| name.replace('/', "."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    /// What each example of a request does wrong.
    async fn wrong(files: &[(&str, &str)], request: &str) -> Vec<Option<String>> {
        let project = Project::new(files);
        let root = &project.context.root;
        let Some(program) = Program::new(root, &in_request(request)) else {
            return Vec::new();
        };
        let tried = program.run(&project.context, CancellationToken::new());
        tried.await.into_iter().map(|tried| tried.wrong).collect()
    }

    #[tokio::test]
    async fn an_example_can_be_followed() {
        let steps = async |files: &[(&str, &str)], request: &str| {
            let project = Project::new(files);
            let example = &in_request(request)[0];
            steps(&project.context, example, CancellationToken::new()).await
        };
        let code = "export function price(value) {\n  const text = value.toFixed(2);\n  return add(text);\n}\n\
                    const add = (text) => text + '$';\n";
        let files = [
            ("package.json", "{\"type\": \"module\"}"),
            ("price.js", code),
        ];
        assert_eq!(
            steps(&files, "price(1) is \"1,00\"").await.unwrap(),
            "price.js\n2: const text = value.toFixed(2);  -> value = 1, value.toFixed(2) = \"1.00\"\n\
             3: return add(text);  -> text = \"1.00\"\n\
             5: const add = (text) => text + '$';  -> text = \"1.00\""
        );
        let code = "def price(value):\n    text = str(value)\n    return add(text)\n\n\
                    def add(text):\n    return text + '$'\n";
        assert_eq!(
            steps(&[("price.py", code)], "price(1) is \"1,00\"")
                .await
                .unwrap(),
            "price.py\n2: text = str(value)  -> value = 1, str(value) = '1'\n\
             3: return add(text)  -> text = '1'\n\
             6: return text + '$'  -> text = '1'"
        );
    }

    #[tokio::test]
    async fn functions_of_scripts_are_called() {
        let price = "console.log('hello');\nexport function price(value) {\n  if (value < 0) throw \
                     new RangeError('no');\n  return value + '\\u00a0€';\n}\nexport const sum = (a, b) => a + b;\n";
        let files = [
            ("package.json", "{\"type\": \"module\"}"),
            ("src/price.js", price),
            ("index.js", "export { price } from './src/price.js';\n"),
        ];
        let request = "price(1) has to give \"1 €\". price(-1) must be null. sum(0.1, 0.2) is 0.3";
        assert_eq!(
            wrong(&files, request).await,
            [
                Some("gives '1\\u00a0€'".to_owned()),
                Some("fails with RangeError: no".to_owned()),
                None,
            ]
        );
        assert!(wrong(&files, "other(1) is 2").await.is_empty());
        // A file that cannot be loaded says nothing about the function.
        let broken = [("a.mjs", "import 'nowhere';\nexport const one = () => 1;\n")];
        assert!(wrong(&broken, "one() is 1").await.is_empty());
    }

    #[tokio::test]
    async fn errors_of_node_can_be_read() {
        let code = "export const price = (v) => v.toLocaleString('de', { style: 'currency', currency: '€' });\n";
        let wrong = wrong(&[("price.mjs", code)], "price(1) is \"1 €\"").await;
        let error = wrong[0].as_deref().unwrap();
        assert!(
            error.starts_with("fails with RangeError") && error.contains('€'),
            "{error}"
        );
    }

    #[tokio::test]
    async fn functions_of_python_are_called() {
        let code = "from .unit import UNIT\n\ndef price(value, unit=None):\n    return [value, unit or UNIT]\n";
        let files = [
            ("src/shop/__init__.py", ""),
            ("src/shop/unit.py", "UNIT = '€'\n"),
            ("src/shop/price.py", code),
        ];
        let request = "price(1, null) is [1, \"€\"], and price(2) must be [1]";
        assert_eq!(
            wrong(&files, request).await,
            [None, Some("gives [2, '€']".to_owned())]
        );
    }
}
