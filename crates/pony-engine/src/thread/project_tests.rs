//! What sessions and agents hear about the shared files of their project.

use std::fs;

use pony_protocol::daemon::ProjectText;
use serde_json::json;

use super::{
    tests::{Client, Fixture, Script, Step},
    *,
};
use crate::{Projects, Roles, settings::AgentSettings};

#[tokio::test]
async fn sessions_and_agents_know_the_downloaded_tools() {
    let mut f = Fixture::new(vec![]);
    let task = json!({"name": "one", "task": "TASK-1", "kind": "explore"});
    f.script = Arc::new(Script {
        steps: Mutex::new(
            vec![
                Step::Call(vec![("agent", task)]),
                Step::Say("Done."),
                Step::Say("Again."),
                Step::Say("And again."),
            ]
            .into(),
        ),
        roles: Mutex::new([("TASK-1", vec![Step::Say("fine")].into())].into()),
        ..Script::default()
    });
    let mut config = f.config();
    let projects = Projects::new(&config.home);
    let text = ProjectText {
        name: "Work".into(),
        cwd: f.root.clone(),
        instructions: String::new(),
        model: None,
        effort: None,
        mode: None,
        copy: false,
    };
    let project = projects.save(None, text).unwrap();
    let folder = projects.tools_folder(&project).unwrap();
    fs::write(folder.join("compiler.zip"), "").unwrap();
    config.project = Some(SessionProject::new(&config.home, project.id));
    config.context = config.context.with_tools(Some(folder.clone()));
    let agents = Agents::new(&AgentSettings::default(), Roles::default());
    config.agents = Some(Arc::new(agents));

    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    client.turn().await;
    let known = folder.join("compiler.zip").display().to_string();
    let requests = f.requests();
    let agent = requests
        .iter()
        .find(|request| request[0].text().contains("TASK-1"));
    for request in [&requests[0], agent.unwrap()] {
        let opening = request[0].text();
        assert_eq!(opening.matches(&known).count(), 1, "{opening}");
    }

    // Another session downloads something.
    let new = folder.join("engine.zip");
    fs::write(&new, "").unwrap();
    for (message, is_told) in [("go on", true), ("and on", false)] {
        client.say(message);
        client.turn().await;
        let last = f.requests().pop().unwrap();
        let text = last.last().unwrap().text();
        assert_eq!(text.contains(&new.display().to_string()), is_told);
        assert!(!text.contains(&known), "{text}");
    }
}

#[tokio::test]
async fn a_model_hears_which_files_of_a_request_are_new() {
    let f = Fixture::new(vec![Step::Say("Done.")]);
    fs::write(f.root.join("shop.js"), "price();\n").unwrap();
    fs::write(f.root.join(".env.local"), "KEY=secret\n").unwrap();
    let mut config = f.config();
    let projects = Projects::new(&config.home);
    let text = ProjectText {
        name: "Work".into(),
        cwd: f.root.clone(),
        instructions: String::new(),
        model: None,
        effort: None,
        mode: None,
        copy: false,
    };
    let project = projects.save(None, text).unwrap();
    let folder = project.folder.display().to_string();
    config.project = Some(SessionProject::new(&config.home, project.id));
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Move the prices from shop.js to price.js, and leave .env.local alone");
    client.turn().await;
    let request = f.requests()[0][0].text();
    assert!(
        request.contains("Not in the project yet: price.js."),
        "{request}"
    );
    assert!(request.contains("1\tprice();\n"), "{request}");
    assert!(!request.contains("secret"), "{request}");
    // There is nothing in it, so that nobody has to look there.
    assert!(!request.contains(&folder), "{request}");
}
