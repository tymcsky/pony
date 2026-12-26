//! Examples in a request that Pony tries, with a scripted model.

use serde_json::json;

use super::{
    tests::{Client, Fixture, Step, texts},
    *,
};

fn write(text: &str) -> Step {
    let input = json!({"path": "double.mjs", "content": text});
    Step::Call(vec![("write_file", input)])
}

/// What the model was told last in each request.
async fn told(mode: Mode, steps: Vec<Step>, before: Option<&str>) -> Vec<String> {
    let f = Fixture::new(steps);
    if let Some(before) = before {
        std::fs::write(f.root.join("double.mjs"), before).unwrap();
    }
    let mut config = f.config();
    config.finish_check = true;
    config.gate.set_mode(mode);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Write double.mjs, so that double(2) has to give 4");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let requests = f.requests();
    let last = requests
        .iter()
        .map(|all| texts(all.last().unwrap()).concat());
    last.collect()
}

#[tokio::test]
async fn an_example_that_is_wrong_goes_back_to_the_model() {
    let steps = vec![
        write("export const double = (x) => x + 1;\n"),
        Step::Say("Done."),
        write("export const double = (x) => x * 2;\n"),
        Step::Say("Now it is done."),
        // Work with several steps is compared with the request.
        Step::Say("Nothing is open."),
    ];
    let told = told(Mode::Auto, steps, None).await;
    assert!(!told[0].contains("Pony tried"), "{}", told[0]);
    let wrong = "- double(2) gives 3, but it has to give 4.";
    assert!(told[1].contains(wrong), "{}", told[1]);
    assert!(told[2].contains("not done yet"), "{}", told[2]);
    assert!(told[2].contains(wrong), "{}", told[2]);
    let right = "- double(2) is right.\nSo these are tested";
    assert!(told[3].contains(right), "{}", told[3]);
}

#[tokio::test]
async fn nothing_runs_that_the_person_would_have_to_allow() {
    let steps = vec![
        write("export const double = (x) => x + 1;\n"),
        Step::Say("Done."),
    ];
    let told = told(Mode::AcceptEdits, steps, None).await;
    assert_eq!(told.len(), 2);
    assert!(!told[1].contains("double(2)"), "{}", told[1]);
}

#[tokio::test]
async fn the_model_hears_what_the_code_gives_before_it_begins() {
    let before = "export const double = (x) => x + 1;\n";
    let told = told(Mode::Auto, vec![Step::Say("I see.")], Some(before)).await;
    assert_eq!(told.len(), 1);
    assert!(
        told[0].contains("before any change:\n- double(2) gives 3"),
        "{}",
        told[0]
    );
    let steps =
        "real values that they read:\ndouble.mjs\n1: export const double = (x) => x + 1;  -> x = 2";
    assert!(told[0].contains(steps), "{}", told[0]);
}

#[tokio::test]
async fn a_model_that_only_looks_hears_again_what_is_wrong() {
    let read = || Step::Call(vec![("read_file", json!({"path": "double.mjs"}))]);
    let steps = vec![
        write("export const double = (x) => x + 1;\n"),
        read(),
        read(),
        read(),
        write("export const double = (x) => x * 2;\n"),
        Step::Say("Done."),
        // Work with several steps is compared with the request.
        Step::Say("Nothing is open."),
    ];
    let told = told(Mode::Auto, steps, None).await;
    assert!(
        told[2].contains("Your last change is already in this"),
        "{}",
        told[2]
    );
    assert!(!told[2].contains("double(2)") && !told[3].contains("double(2)"));
    assert!(
        told[4].contains("still wrong in the project:\n- double(2) gives 3"),
        "{}",
        told[4]
    );
}

#[tokio::test]
async fn general_advice_waits_until_the_example_is_right() {
    let list = |tasks: &str| Step::Call(vec![("update_tasks", json!({ "tasks": tasks }))]);
    let f = Fixture::new(vec![
        write("export const double = (x) => x + 1;\n"),
        write("export const double = (x) => x * 2;\n"),
        list("[]"),
        Step::Say("Done."),
        // Work with several steps is compared with the request.
        Step::Say("Nothing is open."),
    ]);
    let mut config = f.config();
    config.finish_check = true;
    config.gate.set_mode(Mode::Auto);
    let mut client = Client::new(Thread::start(config).unwrap());
    let more = "Leave everything else in the folder as it is. ".repeat(6);
    client.say(&format!(
        "Write double.mjs, so that double(2) has to give 4. {more}"
    ));
    client.turn().await;
    let requests = f.requests();
    let heard = |index: usize| texts(requests[index].last().unwrap()).concat();
    assert!(heard(1).contains("double(2) gives 3"), "{}", heard(1));
    assert!(!heard(1).contains("several points"), "{}", heard(1));
    assert!(heard(2).contains("several points"), "{}", heard(2));
}

#[tokio::test]
async fn a_special_space_comes_with_the_way_to_replace_it() {
    let heard = async |code: &str| {
        let f = Fixture::new(vec![write(code), Step::Say("Done."), Step::Say("Done.")]);
        let mut config = f.config();
        config.finish_check = true;
        config.gate.set_mode(Mode::Auto);
        let mut client = Client::new(Thread::start(config).unwrap());
        client.say("Write double.mjs, so that price(2) has to give \"2 €\"");
        client.turn().await;
        texts(f.requests()[1].last().unwrap()).concat()
    };
    let only = heard("export const price = (x) => x + '\\u00a0€';\n").await;
    assert!(only.contains(r#".replace("\u00a0", " ")"#), "{only}");
    let more = heard("export const price = (x) => x + 1 + '\\u00a0€';\n").await;
    assert!(
        more.contains("special space") && !more.contains(".replace("),
        "{more}"
    );
}

#[tokio::test]
async fn a_change_that_is_there_already_is_not_enough() {
    let edit = json!({
        "path": "double.mjs",
        "old_text": "export const double = (x) => x;",
        "new_text": "export const double = (x) => x + 1;",
    });
    let steps = vec![
        write("export const double = (x) => x + 1;\n"),
        Step::Call(vec![("edit_file", edit)]),
        write("export const double = (x) => x * 2;\n"),
        Step::Say("Done."),
        // Work with several steps is compared with the request.
        Step::Say("Nothing is open."),
    ];
    let told = told(Mode::Auto, steps, None).await;
    assert!(told[2].contains("this change is in place"), "{}", told[2]);
    assert!(
        told[2].contains("still wrong in the project:\n- double(2) gives 3"),
        "{}",
        told[2]
    );
}

#[tokio::test]
async fn a_change_that_makes_no_difference_is_named() {
    let steps = vec![
        write("export const double = (x) => x + 1;\n"),
        write("export const double = (x) => 1 + x;\n"),
        write("export const double = (x) => x * 2;\n"),
        Step::Say("Done."),
        // Work with several steps is compared with the request.
        Step::Say("Nothing is open."),
    ];
    let told = told(Mode::Auto, steps, None).await;
    assert!(
        told[2].contains("made no difference to this, which is still wrong:\n- double(2) gives 3"),
        "{}",
        told[2]
    );
}

#[tokio::test]
async fn a_change_that_reaches_too_far_is_named() {
    let price = |body: &str| format!("export const price = (value, language) => {body};\n");
    let f = Fixture::new(vec![
        write(&price("value + ' €'")),
        Step::Say("Done."),
        write(&price("language === 'de' ? value + ' €' : '€' + value")),
        Step::Say("Done."),
        // Work with several steps is compared with the request.
        Step::Say("Nothing is open."),
    ]);
    std::fs::write(f.root.join("double.mjs"), price("'€' + value")).unwrap();
    let mut config = f.config();
    config.finish_check = true;
    config.gate.set_mode(Mode::Auto);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Change double.mjs, so that price(2, \"de\") has to give \"2 €\". Read double.mjs");
    client.turn().await;
    let requests = f.requests();
    let heard = |index: usize| texts(requests[index].last().unwrap()).concat();
    assert!(!heard(0).contains("\"en\""), "{}", heard(0));
    let changed = "- price(2, \"en\") gives '2 €' now. Before your changes it gave '€2'.";
    let next = "do the new thing only if language is \"de\", and in all other cases what this code did before \
                your changes:\nexport const price = (value, language) => '€' + value;";
    for index in [1, 2] {
        assert!(heard(index).contains(changed), "{}", heard(index));
        assert!(heard(index).contains(next), "{}", heard(index));
        assert!(
            !heard(index).contains("does not use it"),
            "{}",
            heard(index)
        );
    }
    assert!(heard(3).contains("So these are tested"), "{}", heard(3));
}

#[tokio::test]
async fn a_line_that_was_lost_is_shown_again() {
    let currency = "const currency = '€';";
    let price = "export const price = (value) => value + ' ' + currency;";
    let f = Fixture::new(vec![
        write("export const price = (value) => value.toFixed(2);\n"),
        write(&format!(
            "{currency}\nexport const price = (value) => value.toFixed(2) + ' ' + currency;\n"
        )),
        Step::Say("Done."),
        Step::Say("Nothing is open."),
    ]);
    std::fs::write(f.root.join("double.mjs"), format!("{currency}\n{price}\n")).unwrap();
    let mut config = f.config();
    config.finish_check = true;
    config.gate.set_mode(Mode::Auto);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Change double.mjs, so that price(2) has to give \"2.00 €\". Read double.mjs");
    client.turn().await;
    let requests = f.requests();
    let heard = |index: usize| texts(requests[index].last().unwrap()).concat();
    let lost = format!("These lines were there before:\n{currency}\n{price}");
    assert!(heard(1).contains(&lost), "{}", heard(1));
    assert!(!heard(2).contains("took out"), "{}", heard(2));
}
