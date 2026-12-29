//! Finds out whether a project makes something that a person can open.

use std::path::Path;

use serde_json::Value;

/// What a project makes that can be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    None,
    /// JavaScript without a sign of a page, such as a library or a server.
    Package,
    /// Something for a browser, beside code that may have nothing to do with it.
    Page,
    /// The whole project is a program that a person uses, such as a game.
    Program,
}

/// Packages that draw something for a person or serve a page. Others that belong to one of them, such as
/// `@vitejs/plugin-react`, come along with it.
const FOR_PAGES: [&str; 22] = [
    "@angular/core",
    "@remix-run/react",
    "@sveltejs/kit",
    "astro",
    "babylonjs",
    "electron",
    "expo",
    "gatsby",
    "htmx.org",
    "jquery",
    "lit",
    "next",
    "nuxt",
    "parcel",
    "phaser",
    "pixi.js",
    "preact",
    "react-dom",
    "svelte",
    "three",
    "vite",
    "vue",
];

impl App {
    pub fn of(root: &Path) -> Self {
        let has = |files: &[&str]| files.iter().any(|file| root.join(file).exists());
        if has(&["project.godot", "ProjectSettings", "pubspec.yaml"]) {
            return App::Program;
        }
        if has(&["index.html", "public/index.html", "src/index.html"]) {
            return App::Page;
        }
        // Without the file there is no package.
        match std::fs::read_to_string(root.join("package.json")) {
            Ok(package) if is_for_pages(&package) => App::Page,
            Ok(_) => App::Package,
            Err(_) => App::None,
        }
    }
}

/// Whether the text of a `package.json` says that there is a page. The parts of a workspace have
/// their own files, so any of them can have one.
fn is_for_pages(package: &str) -> bool {
    let Ok(package) = serde_json::from_str::<Value>(package) else {
        return false;
    };
    let uses = |name: &str| {
        ["dependencies", "devDependencies"]
            .iter()
            .any(|kind| package[kind].get(name).is_some())
    };
    package.get("workspaces").is_some() || FOR_PAGES.iter().any(|name| uses(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kind_of_a_project_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
        assert_eq!(App::of(dir.path()), App::None);
        write("package.json", r#"{"devDependencies": {"vitest": "3"}}"#);
        assert_eq!(App::of(dir.path()), App::Package);
        write("package.json", r#"{"devDependencies": {"vite": "7"}}"#);
        assert_eq!(App::of(dir.path()), App::Page);
        write("package.json", r#"{"workspaces": ["packages/*"]}"#);
        assert_eq!(App::of(dir.path()), App::Page);
        write("package.json", "{}");
        write("index.html", "");
        assert_eq!(App::of(dir.path()), App::Page);
        write("project.godot", "");
        assert_eq!(App::of(dir.path()), App::Program);
    }
}
