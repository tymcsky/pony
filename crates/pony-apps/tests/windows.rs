//! Opens real programs on Windows.
#![cfg(windows)]

use std::{path::Path, time::Duration};

use pony_apps::{App, Look, Step, Terminal, Window};
use serde_json::json;

const FORM: &str = r#"
Add-Type -AssemblyName System.Windows.Forms
$form = New-Object Windows.Forms.Form
$form.Text = 'Greeter'
$name = New-Object Windows.Forms.TextBox
$name.Top = 10
$button = New-Object Windows.Forms.Button
$button.Text = 'Greet'
$button.Top = 50
$label = New-Object Windows.Forms.Label
$label.Text = 'Nobody yet'
$label.Top = 100
$button.Add_Click({ $label.Text = 'Hello ' + $name.Text; [Console]::WriteLine('greeted') })
$form.Controls.AddRange(@($name, $button, $label))
[void]$form.ShowDialog()
"#;

async fn step(app: &mut dyn App, step: serde_json::Value) {
    let step: Step = serde_json::from_value(step).unwrap();
    app.step(&step).await.unwrap();
}

async fn look(app: &mut dyn App) -> Look {
    app.look(6000, false).await.unwrap()
}

/// The shell waits until Paint is closed, and Paint does not belong to its group.
#[tokio::test]
#[ignore = "shows a window on the screen"]
async fn a_program_of_the_store_is_found_while_the_shell_waits() {
    let mut command = tokio::process::Command::new("powershell.exe");
    command.args(["-NoProfile", "-Command", "mspaint.exe"]);
    let open = tokio::time::timeout(Duration::from_secs(20), Window::open(command));
    let mut app = open.await.expect("it waits for the shell").unwrap();
    let first = look(&mut app).await;
    println!("{}", first.text);
    assert!(first.picture.unwrap().only_colour().is_none());
    step(&mut app, json!({"action": "close"})).await;
}

#[tokio::test]
#[ignore = "shows a window on the screen"]
async fn a_window_is_read_and_used() {
    let mut command = tokio::process::Command::new("powershell.exe");
    command.args(["-NoProfile", "-STA", "-Command", FORM]);
    let mut app = Window::open(command).await.unwrap();
    let first = look(&mut app).await;
    println!("{}\n{:?}", first.text, first.messages);
    assert!(first.text.contains("Greeter") && first.text.contains("Nobody yet"));
    assert!(first.picture.unwrap().only_colour().is_none());

    let part = first.text.lines().find(|line| line.contains("text field"));
    let part = part.and_then(|line| line.split(['[', ']']).nth(1));
    let part = part.expect("a field with a number");
    step(
        &mut app,
        json!({"action": "type", "target": part, "value": "Ann"}),
    )
    .await;
    step(&mut app, json!({"action": "click", "target": "Greet"})).await;
    let after = look(&mut app).await;
    println!("{}\n{:?}", after.text, after.messages);
    assert!(after.text.contains("Hello Ann"));
    assert!(after.messages.join("\n").contains("greeted"));

    step(&mut app, json!({"action": "close"})).await;
}

#[tokio::test]
async fn a_program_in_a_terminal_asks_and_ends() {
    let mut command = std::process::Command::new("powershell.exe");
    let script = "$name = Read-Host 'Name'; Write-Host \"Hello $name\"; exit 3";
    command.args(["-NoProfile", "-Command", script]);
    let mut app = Terminal::open(&command, Path::new("C:\\"), (80, 20)).unwrap();
    let mut text = String::new();
    for _ in 0..20 {
        text.push_str(&look(&mut app).await.text);
        if text.contains("Name") {
            break;
        }
        step(&mut app, json!({"action": "wait", "seconds": 1})).await;
    }
    assert!(text.contains("Name"), "{text}");
    step(&mut app, json!({"action": "type", "value": "Ann\n"})).await;
    step(&mut app, json!({"action": "wait", "seconds": 1})).await;
    let text = look(&mut app).await.text;
    assert!(text.contains("Hello Ann"), "{text}");
    assert!(text.contains("exit code 3"), "{text}");
}
