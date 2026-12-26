//! Follows whether the model tried what a person sees or uses, after it changed that.

use std::path::Path;

use serde_json::Value;

const NOT_OPENED: &str = "You changed what a person sees or uses, but you have not opened it since. \
                          Open it now with open_app, look at the errors, and use what you changed \
                          with use_app, as a person would. Fix what is wrong. Then answer, and say \
                          what you tried. If it cannot be opened here, or if there is nothing to \
                          see, only say so.";

const NOT_USED: &str = "You opened what you changed, but you did not use it. That shows only that it \
                        starts. Go now with use_app to what you changed, use it as a person would, \
                        and see that it has its effect. Fix what is wrong. Then answer, and say what \
                        you tried. A click that missed does not mean that it cannot be used: \
                        look where it is in the picture, or try the keys.";

/// What a project makes that can be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    None,
    /// Something for a browser, beside code that may have nothing to do with it.
    Page,
    /// The whole project is a program that a person uses, such as a game.
    Program,
}

impl App {
    pub fn of(root: &Path) -> Self {
        let has = |files: &[&str]| files.iter().any(|file| root.join(file).exists());
        if has(&["project.godot", "ProjectSettings", "pubspec.yaml"]) {
            return App::Program;
        }
        let pages = [
            "index.html",
            "public/index.html",
            "src/index.html",
            "package.json",
        ];
        match has(&pages) {
            true => App::Page,
            false => App::None,
        }
    }
}

/// What the model still has to do with something that it changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Owes {
    #[default]
    Nothing,
    /// Colours and sizes only have to be seen.
    Look,
    Use,
}

#[derive(Default)]
pub struct Shown {
    /// For the files of a page.
    page: Owes,
    /// For all code.
    program: Owes,
    /// Whether it was opened since the last change.
    is_open: bool,
    /// Whether the model opened a program in this session. Then the project has one.
    has_program: bool,
    asked_to_open: bool,
    asked_to_use: bool,
}

impl Shown {
    /// Begins a new request.
    pub fn start(&mut self) {
        *self = Shown {
            has_program: self.has_program,
            ..Shown::default()
        };
    }

    /// Notes what a call that succeeded did.
    pub fn follow(&mut self, name: &str, input: &Value) {
        match name {
            "edit_file" | "write_file" => {
                let path = input["path"].as_str().unwrap_or_default();
                self.change(page_file(path), program_file(path));
            }
            // Without a kind, an agent only looks.
            "agent" if input["kind"].as_str().is_some_and(|kind| kind != "explore") => {
                self.change(Owes::Use, Owes::Use);
            }
            "open_app" => {
                self.has_program |= input["kind"].as_str().is_some_and(|kind| kind != "web");
                self.look();
            }
            "use_app" if is_used(input) => (self.page, self.program) = Default::default(),
            "use_app" => self.look(),
            _ => {}
        }
    }

    fn change(&mut self, page: Owes, program: Owes) {
        self.is_open &= page.max(program) == Owes::Nothing;
        self.page = self.page.max(page);
        self.program = self.program.max(program);
    }

    fn look(&mut self) {
        self.is_open = true;
        for owes in [&mut self.page, &mut self.program] {
            if *owes == Owes::Look {
                *owes = Owes::Nothing;
            }
        }
    }

    /// What to tell a model that wants to end its turn. Each thing is said once in a request.
    pub fn note(&mut self, app: App) -> Option<&'static str> {
        let owes = match app {
            App::Program => self.program,
            App::Page | App::None if self.has_program => self.program,
            App::Page => self.page,
            App::None => Owes::Nothing,
        };
        if owes == Owes::Nothing {
            return None;
        }
        let (asked, note) = match self.is_open {
            true => (&mut self.asked_to_use, NOT_USED),
            false => (&mut self.asked_to_open, NOT_OPENED),
        };
        (!std::mem::replace(asked, true)).then_some(note)
    }
}

/// Whether the steps do something in the app, and not only look at it.
fn is_used(input: &Value) -> bool {
    let steps = input["steps"].as_array().map_or(&[][..], Vec::as_slice);
    steps.iter().any(|step| {
        !matches!(
            step["action"].as_str(),
            None | Some("wait" | "zoom" | "resize" | "reload" | "close")
        )
    })
}

fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, extension)| extension)
}

/// What a change of a file asks for if the project has a page.
fn page_file(path: &str) -> Owes {
    let name = path.to_lowercase();
    if is_test(&name) || name.ends_with(".d.ts") || name.contains(".config.") {
        return Owes::Nothing;
    }
    match extension(&name) {
        "css" | "scss" | "sass" | "less" => Owes::Look,
        "html" | "htm" | "js" | "mjs" | "jsx" | "ts" | "tsx" | "vue" | "svelte" | "astro"
        | "glsl" | "wgsl" => Owes::Use,
        _ => Owes::Nothing,
    }
}

/// The same if the whole project is a program.
fn program_file(path: &str) -> Owes {
    let name = path.replace('\\', "/").to_lowercase();
    if !is_code(path) || is_test(&name) {
        return Owes::Nothing;
    }
    page_file(path).max(match extension(&name) {
        "css" | "scss" | "sass" | "less" => Owes::Look,
        _ => Owes::Use,
    })
}

/// Whether a file can have a mistake that only shows when something runs. That leaves out text and
/// settings, and files without a name for what is in them.
pub(super) fn is_code(path: &str) -> bool {
    let name = path.replace('\\', "/").to_lowercase();
    let name = name.rsplit('/').next().unwrap_or_default();
    !matches!(
        extension(name),
        "" | "md"
            | "txt"
            | "rst"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "lock"
            | "ini"
            | "cfg"
            | "csv"
            | "gitignore"
    )
}

/// Whether a path, in small letters, is that of a test.
pub(super) fn is_test(path: &str) -> bool {
    let path = path.replace('\\', "/");
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let stem = name.split('.').next().unwrap_or_default();
    name.contains(".test.")
        || name.contains(".spec.")
        || stem.starts_with("test_")
        || stem.ends_with("_test")
        || (folders.split('/')).any(|folder| matches!(folder, "test" | "tests"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn edit(shown: &mut Shown, path: &str) {
        shown.follow("edit_file", &json!({ "path": path }));
    }

    fn act(shown: &mut Shown, action: &str) {
        shown.follow("use_app", &json!({"steps": [{"action": action}]}));
    }

    #[test]
    fn opening_a_program_is_not_enough() {
        let mut shown = Shown::default();
        edit(&mut shown, "scripts\\player.gd");
        assert_eq!(shown.note(App::Program), Some(NOT_OPENED));
        assert_eq!(shown.note(App::Program), None);
        shown.follow("open_app", &json!({"kind": "window"}));
        act(&mut shown, "wait");
        assert_eq!(shown.note(App::Program), Some(NOT_USED));
        assert_eq!(shown.note(App::Program), None);

        shown.start();
        edit(&mut shown, "scripts/player.gd");
        act(&mut shown, "press");
        act(&mut shown, "close");
        assert_eq!(shown.note(App::Program), None);
        // It changed again after that.
        edit(&mut shown, "scripts/player.gd");
        assert_eq!(shown.note(App::Program), Some(NOT_OPENED));
    }

    #[test]
    fn a_program_that_was_opened_before_is_known() {
        let mut shown = Shown::default();
        edit(&mut shown, "src/main.rs");
        assert_eq!(shown.note(App::None), None);
        shown.follow("open_app", &json!({"kind": "terminal"}));
        shown.start();
        edit(&mut shown, "README.md");
        edit(&mut shown, "tests/cli.rs");
        edit(&mut shown, "test_run.gd");
        assert_eq!(shown.note(App::None), None);
        edit(&mut shown, "src/main.rs");
        assert_eq!(shown.note(App::None), Some(NOT_OPENED));
    }

    #[test]
    fn a_style_only_has_to_be_seen() {
        let mut shown = Shown::default();
        edit(&mut shown, "src/server.rs");
        edit(&mut shown, "src/app.test.ts");
        assert_eq!(shown.note(App::Page), None);
        edit(&mut shown, "app.css");
        assert_eq!(shown.note(App::Page), Some(NOT_OPENED));
        shown.follow("open_app", &json!({}));
        assert_eq!(shown.note(App::Page), None);
        edit(&mut shown, "js/Game.js");
        shown.follow("open_app", &json!({}));
        assert_eq!(shown.note(App::Page), Some(NOT_USED));
    }

    #[test]
    fn the_kind_of_a_project_is_found() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(App::of(dir.path()), App::None);
        std::fs::write(dir.path().join("package.json"), "{}").unwrap();
        assert_eq!(App::of(dir.path()), App::Page);
        std::fs::write(dir.path().join("project.godot"), "").unwrap();
        assert_eq!(App::of(dir.path()), App::Program);
    }
}
