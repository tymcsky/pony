//! When the model is told to look something up on the web, with a scripted model.

use pony_tools::{SearchService, WebSearch};
use serde_json::json;

use super::{
    tests::{Client, Fixture, Step},
    *,
};

const HINT: &str = "You looked nothing up on the web";

/// What the model saw with the second request of the person, after it changed a file for the first.
async fn second_message(with_search: bool) -> String {
    let f = Fixture::new(vec![
        Step::Call(vec![(
            "write_file",
            json!({"path": "new.txt", "content": "x"}),
        )]),
        Step::Say("Done."),
        Step::Say("I see."),
    ]);
    let mut config = f.config();
    config.checkpoints = None;
    config.gate.set_mode(Mode::AcceptEdits);
    if with_search {
        let search = WebSearch::new(SearchService::Tavily, None, None).unwrap();
        config.tools.push(Arc::new(search.unwrap()));
    }
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Make it like the original");
    client.turn().await;
    client.say("still not right");
    client.turn().await;
    let requests = f.requests();
    assert!(!requests[0].last().unwrap().text().contains(HINT));
    requests[2].last().unwrap().text()
}

#[tokio::test]
async fn a_model_that_changed_something_from_memory_is_told_to_search() {
    let text = second_message(true).await;
    assert!(
        text.contains(HINT) && text.contains("still not right"),
        "{text}"
    );
    assert!(!second_message(false).await.contains(HINT));
}
