//! Moves functions and other parts of a file to another one with one call. The model does not have to write
//! the code again, which is slow and where small models make mistakes, and the imports fit afterwards.

mod circle;
mod follow;
mod plan;

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    Action, Prepared, Running, Tool, ToolContext, ToolOutput,
    edit::{
        changed_lines,
        several::{self, FileChange},
    },
    imports, parse, paths,
};

pub struct MoveCode;

#[derive(Deserialize)]
struct Input {
    names: Vec<String>,
    from: String,
    to: String,
}

struct Moving {
    /// What was done, for the model.
    done: String,
    changes: Vec<FileChange>,
}

impl Tool for MoveCode {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "move_code".into(),
            description:
                "Moves functions, classes, constants and types from one file to another as they are, \
                 and corrects the imports in the whole project. The other file is created if it does not \
                 exist. Use this instead of writing the code again, for example to split a file. For \
                 JavaScript modules, TypeScript and Python."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "names": {
                        "type": "array",
                        "items": {"type": "string"},
                        "description": "What to move, by its names at the top level of the file",
                    },
                    "from": {"type": "string", "description": "The file that has it now"},
                    "to": {"type": "string", "description": "The file that gets it"},
                },
                "required": ["names", "from", "to"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String> {
        let input: Input = parse(input)?;
        let root = &context.root;
        let from = paths::resolve(root, &input.from)?;
        let to = paths::resolve(root, &input.to)?;
        if input.names.is_empty() {
            return Err("Nothing was moved: names is empty.".into());
        }
        if from == to {
            return Err("Nothing was moved: from and to are the same file.".into());
        }
        if !from.starts_with(root) || !to.starts_with(root) {
            return Err("Nothing was moved: this only works in the project.".into());
        }
        if !from.is_file() {
            return Err(format!(
                "Nothing was moved: there is no file {}.",
                input.from
            ));
        }
        if !imports::can_move(&from, &to) {
            return Err(
                "Nothing was moved: this only works from one JavaScript module, TypeScript or Python file to \
                 another one. Use edit_file and write_file here."
                    .into(),
            );
        }
        let plan = plan::plan(root, &from, &to, &input.names)?;
        let (from, to) = (paths::display(root, &from), paths::display(root, &to));
        let names = input.names.join(", ");
        let mut done = format!("Moved {names} from {from} to {to}, with the imports corrected.\n");
        for change in &plan.changes[1..] {
            let before = change.before.as_deref().unwrap_or_default();
            let shown = changed_lines(before.as_bytes(), change.after.as_bytes());
            done.push_str(&format!(
                "\n{} now:\n{shown}",
                paths::display(root, &change.path)
            ));
        }
        done.push_str(&format!(
            "\n{from} now:\n{}",
            outline(&plan.changes[0].after)
        ));
        for note in &plan.notes {
            done.push_str(&format!("\n[{note}]\n"));
        }
        Ok(Prepared {
            access: several::access(&plan.changes),
            title: format!("Move {names} from {from} to {to}"),
            diff: Some(several::diffs(root, &plan.changes)),
            action: Box::new(Moving {
                done,
                changes: plan.changes,
            }),
        })
    }
}

/// The start of a file that lost some parts. The rest of it is as the model knows it.
fn outline(code: &str) -> String {
    const MAX_LINES: usize = 30;
    let lines: Vec<&str> = code.lines().collect();
    let mut text = String::new();
    for (index, line) in lines.iter().take(MAX_LINES).enumerate() {
        text.push_str(&format!("{}\t{line}\n", index + 1));
    }
    if lines.len() > MAX_LINES {
        text.push_str(&format!("[and on to line {}]\n", lines.len()));
    }
    if lines.is_empty() {
        text.push_str("(empty)\n");
    }
    text
}

#[async_trait]
impl Action for Moving {
    async fn run(self: Box<Self>, context: &ToolContext, _: Running) -> ToolOutput {
        match several::write(context, self.changes) {
            Ok(mistakes) => ToolOutput::ok(self.done + &mistakes),
            Err(error) => ToolOutput::error(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        edit::{EditFile, WriteFile},
        testing::Project,
    };

    const SHOP: &str = "\
import { log } from './log.js';
import fs from 'node:fs';

const TAX = 0.2;
let discounts = 0;

/** With tax. */
export function price(net) {
  return round(net * (1 + TAX));
}

export function discounted(net, percent) {
  discounts++;
  log('discount');
  return price(net * (1 - percent / 100));
}

export const discountCount = () => discounts;

function round(value) {
  return Math.round(value * 100) / 100;
}

export class Cart {
  #items = [];

  get total() {
    return round(this.#items.reduce((sum, item) => sum + price(item), 0));
  }
}
";

    async fn relocate(project: &Project, names: &[&str], from: &str, to: &str) -> ToolOutput {
        let input = json!({"names": names, "from": from, "to": to});
        project.call(&MoveCode, input).await
    }

    #[tokio::test]
    async fn a_class_gets_what_it_needs_from_its_old_file() {
        let project = Project::new(&[
            ("shop.js", SHOP),
            ("log.js", "export const log = () => {};\n"),
        ]);
        let output = relocate(&project, &["Cart"], "shop.js", "cart.js").await;
        assert!(!output.is_error, "{}", output.text);
        let cart = project.text("cart.js");
        assert!(
            cart.starts_with("import { price, round } from './shop.js';\n\nexport class Cart {\n"),
            "{cart}"
        );
        let shop = project.text("shop.js");
        assert!(
            shop.contains("\nexport function round(") && !shop.contains("Cart"),
            "{shop}"
        );
        assert!(
            output
                .text
                .contains("add: export { Cart } from \"./cart.js\";"),
            "{}",
            output.text
        );
        assert_eq!(project.context.mistakes(), None);
    }

    #[tokio::test]
    async fn the_rest_of_a_file_takes_what_moved_from_its_new_place() {
        let project = Project::new(&[
            ("shop.js", SHOP),
            ("log.js", "export const log = () => {};\n"),
            (
                "main.js",
                "import { Cart, price as cost } from './shop.js';\ncost(1);\n",
            ),
            (
                "all.js",
                "import * as shop from './shop.js';\nshop.price(1);\n",
            ),
            (
                "own.js",
                "import * as shop from './shop.js';\nconst price = shop.price(1);\n",
            ),
            ("every.js", "export * from './shop.js';\n"),
            (
                "lib/index.js",
                "export { price, Cart } from '../shop.js';\n",
            ),
        ]);
        let names = [
            "TAX",
            "discounts",
            "price",
            "discounted",
            "discountCount",
            "round",
        ];
        let output = relocate(&project, &names, "shop.js", "lib/price.js").await;
        assert!(!output.is_error, "{}", output.text);
        let shop = project.text("shop.js");
        assert!(
            shop.starts_with(
                "import fs from 'node:fs';\nimport { price, round } from './lib/price.js';\n\nexport class Cart {"
            ),
            "{shop}"
        );
        let price = project.text("lib/price.js");
        assert!(
            price.starts_with(
                "import { log } from '../log.js';\n\nconst TAX = 0.2;\nlet discounts = 0;\n\n/** With tax. */\n"
            ),
            "{price}"
        );
        assert!(price.contains("\nexport function round("), "{price}");
        assert_eq!(
            project.text("main.js"),
            "import { Cart } from './shop.js';\nimport { price as cost } from './lib/price.js';\ncost(1);\n"
        );
        assert_eq!(
            project.text("lib/index.js"),
            "export { Cart } from '../shop.js';\nexport { price } from './price.js';\n"
        );
        assert_eq!(
            project.text("every.js"),
            "export * from './shop.js';\nexport { discountCount, discounted, price } from './lib/price.js';\n"
        );
        assert_eq!(
            project.text("all.js"),
            "import { price } from './lib/price.js';\nprice(1);\n"
        );
        assert!(
            output.text.contains("own.js uses shop.price"),
            "{}",
            output.text
        );
        assert_eq!(project.context.mistakes(), None);
    }

    #[tokio::test]
    async fn what_cannot_be_split_stays_together() {
        let project = Project::new(&[
            ("shop.js", SHOP),
            ("price.js", "export const round = 1;\n"),
            (
                "odd.js",
                "export default function main() {}\nfunction a() {}\nexport { a as b };\n",
            ),
        ]);
        for (names, from, expected) in [
            (
                vec!["discounts"],
                "shop.js",
                "discounts is changed by discounted, which stays",
            ),
            (
                vec!["round"],
                "shop.js",
                "price.js already has its own round",
            ),
            (vec!["missing"], "shop.js", "It defines Cart, TAX,"),
            (vec!["main"], "odd.js", "is the default export"),
            (vec!["a"], "odd.js", "exported as b"),
            (vec!["a"], "none.js", "no file none.js"),
        ] {
            let output = relocate(&project, &names, from, "price.js").await;
            assert!(
                output.is_error && output.text.contains(expected),
                "{}",
                output.text
            );
        }
        assert_eq!(project.text("shop.js"), SHOP);

        let output = relocate(&project, &["discounted"], "shop.js", "less.js").await;
        assert!(
            output.text.contains("[discounts moved too"),
            "{}",
            output.text
        );
        assert!(project.text("less.js").starts_with(
            "import { log } from './log.js';\nimport { price } from './shop.js';\n\nexport let discounts = 0;\n"
        ));
        assert!(
            project
                .text("shop.js")
                .contains("\nimport { discounts } from './less.js';\n")
        );
    }

    #[tokio::test]
    async fn a_copy_that_the_model_wrote_gives_way() {
        let project = Project::new(&[
            ("shop.js", SHOP),
            ("log.js", "export const log = () => {};\n"),
        ]);
        let copy = "function round(value) {\n\treturn Math.round(value * 100) / 100;\n}\n";
        let input = json!({"path": "round.js", "content": copy});
        let written = project.call(&WriteFile, input).await.text;
        let (_, call) = written.split_once("move_code with ").unwrap();
        let (call, _) = call.split_once(". That").unwrap();
        let call: Value = serde_json::from_str(call).unwrap();
        let expected = json!({"from": "shop.js", "names": ["round"], "to": "round.js"});
        assert_eq!(call, expected);
        // A model that writes it again hears what is left.
        for (tool, input) in [
            (
                &WriteFile as &dyn Tool,
                json!({"path": "round.js", "content": copy}),
            ),
            (
                &EditFile,
                json!({"path": "round.js", "old_text": "", "new_text": copy}),
            ),
        ] {
            let again = project.call(tool, input).await.text;
            assert!(again.contains("What is left is in shop.js"), "{again}");
        }
        let output = project.call(&MoveCode, call).await;
        assert!(!output.is_error, "{}", output.text);
        assert_eq!(
            project.text("round.js").matches("function round").count(),
            1
        );
        assert!(
            project
                .text("round.js")
                .starts_with("export function round")
        );
        assert!(!project.text("shop.js").contains("function round"));

        let own = json!({"path": "own.js", "content": "export function price() {}\n"});
        let written = project.call(&WriteFile, own).await.text;
        assert!(!written.contains("move_code"), "{written}");
    }

    #[tokio::test]
    async fn python_and_typescript_work_too() {
        let project = Project::new(&[
            (
                "shop/all.py",
                "\"\"\"The shop.\"\"\"\nimport os\nfrom .log import log\n\nTAX = 0.2\n\n\n\
                 def price(net):\n    log(os.name)\n    return net * (1 + TAX)\n\n\n\
                 def total(nets):\n    return sum(price(net) for net in nets)\n",
            ),
            ("shop/__init__.py", "from .all import price, total\n"),
            ("shop/log.py", "def log(x): pass\n"),
            (
                "shop/late.py",
                "from . import all as every\n\ndef f():\n    from .all import price as cost, total\n    return every.TAX\n",
            ),
            ("test_all.py", "from shop.all import price\nprice(1)\n"),
        ]);
        let output = relocate(&project, &["price", "TAX"], "shop/all.py", "shop/price.py").await;
        assert!(!output.is_error, "{}", output.text);
        assert_eq!(
            project.text("shop/price.py"),
            "import os\nfrom .log import log\n\n\nTAX = 0.2\n\n\ndef price(net):\n    log(os.name)\n    return net * (1 + TAX)\n"
        );
        assert_eq!(
            project.text("shop/all.py"),
            "\"\"\"The shop.\"\"\"\nfrom .price import price\n\ndef total(nets):\n    return sum(price(net) for net in nets)\n"
        );
        assert_eq!(
            project.text("shop/__init__.py"),
            "from .all import total\nfrom .price import price\n"
        );
        assert_eq!(
            project.text("shop/late.py"),
            "from . import price\n\ndef f():\n    from .price import price as cost\n    from .all import total\n    return price.TAX\n"
        );
        assert_eq!(
            project.text("test_all.py"),
            "from shop.price import price\nprice(1)\n"
        );

        let project = Project::new(&[(
            "src/a.ts",
            "type Item = { net: number };\r\n\r\nexport const cost = (item: Item) => item.net;\r\n",
        )]);
        let output = relocate(&project, &["cost"], "src/a.ts", "src/cost.ts").await;
        assert!(!output.is_error, "{}", output.text);
        assert!(project.text("src/a.ts").starts_with("export type Item = "));
        assert_eq!(
            project.text("src/cost.ts"),
            "import type { Item } from \"./a\";\r\n\r\nexport const cost = (item: Item) => item.net;\r\n"
        );
    }
    #[tokio::test]
    async fn files_that_would_need_each_other_to_start_are_not_made() {
        let code = "LIMIT = 3\n\n\ndef low(n):\n    return min(n, LIMIT)\n\n\n\
                    def mid(n):\n    return low(n)\n\n\ndef high(n):\n    return mid(n) + low(n)\n";
        let project = Project::new(&[("a.py", code)]);
        let output = relocate(&project, &["mid"], "a.py", "b.py").await;
        assert!(
            output.is_error && output.text.contains(r#""names":["high","mid"]"#),
            "{}",
            output.text
        );
        let output = relocate(&project, &["low"], "a.py", "b.py").await;
        assert!(
            output.text.contains(r#""names":["LIMIT","low"]"#),
            "{}",
            output.text
        );
        let output = relocate(&project, &["LIMIT", "low"], "a.py", "b.py").await;
        assert!(!output.is_error, "{}", output.text);

        // Scripts can need each other, but not while they are loaded.
        let code = "export class A {}\nexport class B extends A {}\nexport const make = () => new B();\n\
                    export const one = make();\n";
        let project = Project::new(&[("a.js", code)]);
        let output = relocate(&project, &["B"], "a.js", "b.js").await;
        assert!(
            output.is_error && output.text.contains(r#""names":["A","B"]"#),
            "{}",
            output.text
        );
        let output = relocate(&project, &["make"], "a.js", "b.js").await;
        assert!(output.is_error, "{}", output.text);
        let project = Project::new(&[("a.js", SHOP)]);
        let output = relocate(&project, &["discountCount", "price"], "a.js", "b.js").await;
        assert!(!output.is_error, "{}", output.text);
    }

    #[tokio::test]
    async fn python_modules_keep_their_public_names() {
        let project = Project::new(&[
            (
                "shop/__init__.py",
                "from .all import *\n\nBASE = 1\n\n\ndef base():\n    return BASE\n",
            ),
            (
                "shop/all.py",
                "try:\n    import ssl\nexcept ImportError:\n    ssl = None\n\n__all__ = ['a', 'b']\n\n\n\
                 def a():\n    return ssl\n\n\ndef b():\n    return 1\n",
            ),
        ]);
        let output = relocate(&project, &["a"], "shop/all.py", "shop/a.py").await;
        assert!(!output.is_error, "{}", output.text);
        assert_eq!(
            project.text("shop/a.py"),
            "try:\n    import ssl\nexcept ImportError:\n    ssl = None\n\ndef a():\n    return ssl\n"
        );
        assert!(project.text("shop/all.py").contains("__all__ = ['b']"));
        let package = project.text("shop/__init__.py");
        assert!(
            package.starts_with("from .all import *\nfrom .a import a\n"),
            "{package}"
        );
        let output = relocate(&project, &["base"], "shop/__init__.py", "shop/base.py").await;
        assert!(!output.is_error, "{}", output.text);
        assert!(
            project
                .text("shop/base.py")
                .starts_with("from . import BASE\n")
        );
        let output = relocate(&project, &["__all__"], "shop/all.py", "shop/a.py").await;
        assert!(
            output.text.contains("belongs to the file"),
            "{}",
            output.text
        );
    }
}
