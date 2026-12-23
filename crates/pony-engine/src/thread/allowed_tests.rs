//! Models that work without sub-agents, with a scripted model.

use serde_json::json;

use super::{
    tests::{Client, Fixture, Script, Step},
    *,
};
use crate::{Roles, settings::AgentSettings};

fn alone() -> ModelSettings {
    ModelSettings {
        sub_agents: Some(false),
        ..ModelSettings::default()
    }
}

fn config(f: &Fixture, model: &str, agents: AgentSettings) -> ThreadConfig {
    ThreadConfig {
        agents: Some(Arc::new(Agents::new(&agents, Roles::default()))),
        model: model.into(),
        models: [
            ("small".into(), alone()),
            ("big".into(), ModelSettings::default()),
            ("cloud".into(), ModelSettings::default()),
        ]
        .into(),
        ..f.config()
    }
}

fn with_model(name: &str) -> AgentSettings {
    AgentSettings {
        model: Some(name.into()),
        ..AgentSettings::default()
    }
}

/// Whether each request offered agents. The prompt and the tools have to agree.
fn offered(f: &Fixture) -> Vec<bool> {
    let offers = f.script.offers.lock().unwrap();
    let offered = offers.iter().map(|(system, tools)| {
        let has_tool = tools.iter().any(|name| name == "agent");
        assert_eq!(system.contains("# Agents\n"), has_tool);
        assert!(system.contains("# Permissions\n") && tools.iter().any(|t| t == "read_file"));
        has_tool
    });
    offered.collect()
}

async fn is_offered(f: &Fixture, config: ThreadConfig) -> bool {
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let requests = f.requests();
    let told = requests.last().unwrap()[0].text().contains("<agents>");
    let offered = *offered(f).last().unwrap();
    assert_eq!(told, offered);
    offered
}

#[tokio::test]
async fn a_model_can_work_without_agents() {
    let f = Fixture::new((0..6).map(|_| Step::Say("Done.")).collect());
    let same = AgentSettings::default;
    assert!(is_offered(&f, config(&f, "big", same())).await);
    assert!(!is_offered(&f, config(&f, "small", same())).await);
    // It cannot be the model of the agents either.
    assert!(!is_offered(&f, config(&f, "big", with_model("small"))).await);
    // Its server has no room for another model.
    assert!(!is_offered(&f, config(&f, "small", with_model("big"))).await);
    // But one on another server can work for it.
    let mut elsewhere = config(&f, "small", with_model("cloud"));
    let server = Server {
        provider: f.script.clone(),
        lane: Arc::default(),
    };
    elsewhere.other_servers.insert("cloud".into(), Ok(server));
    assert!(is_offered(&f, elsewhere).await);
    let mut off = config(&f, "big", same());
    off.agents = None;
    assert!(!is_offered(&f, off).await);
}

#[tokio::test]
async fn a_name_without_settings_stands_for_what_the_server_has_loaded() {
    for (file, expected) in [("/models/small.gguf", false), ("/models/big.gguf", true)] {
        let mut f = Fixture::new(vec![]);
        f.script = Arc::new(Script {
            steps: Mutex::new([Step::Say("Done.")].into()),
            model_file: Some(file.into()),
            ..Script::default()
        });
        let mut config = config(&f, "local", AgentSettings::default());
        let small = config.models.get_mut("small").unwrap();
        small.server = Some(pony_local::ServerProgram {
            args: ["-m", "C:\\models\\small.gguf"].map(Into::into).into(),
            ..Default::default()
        });
        assert_eq!(is_offered(&f, config).await, expected, "{file}");
    }
}

#[tokio::test]
async fn another_model_in_the_middle_of_a_session_changes_what_it_can_do() {
    let start = json!({"name": "one", "task": "TASK-1"});
    let f = Fixture::new(vec![
        Step::Say("Hello."),
        // Small models sometimes repeat a call from before that they no longer have.
        Step::Call(vec![("agent", start)]),
        Step::Say("Done."),
        Step::Say("Done again."),
    ]);
    let config = config(&f, "big", AgentSettings::default());
    let mut client = Client::new(Thread::start(config).unwrap());
    for model in ["big", "small", "big"] {
        client.thread.send(Command::Configure {
            model: Some(model.into()),
            effort: None,
        });
        client.say("go");
        assert_eq!(client.turn().await.0, TurnStatus::Completed);
    }
    assert_eq!(offered(&f), [true, false, false, true]);
    let requests = f.requests();
    let has = |index: usize, text: &str| requests[index].iter().any(|m| m.text().contains(text));
    assert!(!has(0, prompt::NO_AGENTS) && has(1, prompt::NO_AGENTS));
    assert!(!has(2, prompt::AGENTS_AGAIN) && has(3, prompt::AGENTS_AGAIN));
    let answer = super::tests::results(requests[2].last().unwrap())[0].1;
    assert!(
        answer.contains("turned sub-agents off for the model small"),
        "{answer}"
    );
}
