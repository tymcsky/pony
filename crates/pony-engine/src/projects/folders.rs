//! The project that each folder has. Pony makes it with the first session there, so that every
//! session is in a project, and the user can add instructions and files to it whenever they want.

use std::{
    fs::{self, File},
    path::Path,
};

use pony_protocol::{
    daemon::{Project, ProjectText},
    now_ms,
};

use super::{MAX_NAME, Projects, Saved};

impl Projects {
    /// The project of a folder. It is made if there is none. Between several, it is the first one
    /// that was made, and only the user can choose another.
    pub fn of_folder(&self, cwd: &Path) -> Result<Project, String> {
        if let Some(own) = self.first_in(cwd) {
            return Ok(own);
        }
        let failed = |error| format!("Cannot save the project: {error}.");
        fs::create_dir_all(&self.folder).map_err(failed)?;
        // Several sessions can start in a new folder at once, also in several programs.
        let lock = File::create(self.folder.join(".lock")).map_err(failed)?;
        lock.lock().map_err(failed)?;
        if let Some(own) = self.first_in(cwd) {
            return Ok(own);
        }
        let text = ProjectText {
            name: self.free_name(cwd),
            cwd: cwd.into(),
            instructions: String::new(),
            model: None,
            effort: None,
            mode: None,
            copy: false,
        };
        let id = self.make_folder(&text.name)?;
        self.write(
            &id,
            &Saved {
                created_ms: now_ms(),
                project: text,
                automatic: true,
            },
        )
    }

    /// The same, but `None` if there is none.
    pub fn first_in(&self, cwd: &Path) -> Option<Project> {
        let all = self.list().into_iter();
        all.filter(|project| project.text.cwd == cwd)
            .min_by(|a, b| (a.created_ms, &a.id).cmp(&(b.created_ms, &b.id)))
    }

    /// The name of the folder. If a project has it, the folder around it tells them apart.
    fn free_name(&self, cwd: &Path) -> String {
        let of = |path: &Path| path.file_name().map(|name| name.to_string_lossy().into());
        // The top folder of a drive has no name.
        let name = of(cwd).unwrap_or_else(|| cwd.display().to_string());
        let is_taken = |project: &Project| project.text.name.eq_ignore_ascii_case(&name);
        let around = cwd.parent().and_then(of);
        let name = match around.filter(|_| self.list().iter().any(is_taken)) {
            Some(around) => format!("{name} ({around})"),
            None => name,
        };
        let name = name.chars().filter(|c| !c.is_control()).take(MAX_NAME);
        let name = name.collect::<String>();
        match name.trim() {
            "" => "Project".into(),
            name => name.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::tests::{file, text};

    #[test]
    fn each_folder_gets_one_project() {
        let dir = tempfile::tempdir().unwrap();
        let projects = Projects::new(&dir.path().join("home"));
        let work = dir.path().join("ann/app");
        let made: Vec<_> = std::thread::scope(|scope| {
            let starts: Vec<_> = (0..4)
                .map(|_| scope.spawn(|| projects.of_folder(&work).unwrap().id))
                .collect();
            starts.into_iter().map(|one| one.join().unwrap()).collect()
        });
        assert!(made.iter().all(|id| *id == made[0]));
        assert_eq!(projects.list().len(), 1);
        assert_eq!(projects.named("app").unwrap().text.cwd, work);
        let other = projects.of_folder(&dir.path().join("ben/app")).unwrap();
        assert_eq!(other.text.name, "app (ben)");
        let long = dir.path().join("long".repeat(40));
        assert_eq!(projects.of_folder(&long).unwrap().text.name.len(), MAX_NAME);
        assert!(
            !projects
                .of_folder(Path::new("/"))
                .unwrap()
                .text
                .name
                .is_empty()
        );
    }

    #[test]
    fn the_first_project_that_the_user_makes_takes_the_place_of_the_automatic_one() {
        let dir = tempfile::tempdir().unwrap();
        let projects = Projects::new(&dir.path().join("home"));
        let work = dir.path().join("app");
        let automatic = projects.of_folder(&work).unwrap().id;
        let club = projects.save(None, text("Club", &work)).unwrap();
        assert_eq!((&club.id, club.text.name.as_str()), (&automatic, "Club"));
        // Now it is one that the user made, so another one is a second project.
        let second = projects.save(None, text("Second", &work)).unwrap();
        assert_ne!(second.id, automatic);
        assert_eq!(projects.of_folder(&work).unwrap().id, automatic);

        // One with a file of the user is theirs too.
        let other = dir.path().join("other");
        let used = projects.of_folder(&other).unwrap().id;
        projects.add_file(&used, &file("brief.md", b"one")).unwrap();
        assert_ne!(projects.save(None, text("New", &other)).unwrap().id, used);
    }
}
