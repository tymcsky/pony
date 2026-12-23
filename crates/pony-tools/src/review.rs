//! The findings of a review, which the person goes through one by one.

use std::fmt::Write;

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, parse};

pub struct ReportFindings;

#[derive(Deserialize)]
struct Input {
    findings: Vec<Finding>,
}

/// The interface also reads these fields, straight from the input of the call.
#[derive(Deserialize)]
struct Finding {
    title: String,
    detail: String,
    severity: Severity,
    path: Option<String>,
    line: Option<u32>,
    /// The text of that line, by which the interface finds it again after the file changed.
    #[serde(rename = "code")]
    _code: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Severity {
    High,
    Medium,
    Low,
}

struct Show(String);

impl Tool for ReportFindings {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "report_findings".into(),
            description: "Shows the person what a code review found, as a list. They go through \
                          it, and can have you fix each finding. Use it at the end of a review, \
                          once, with all findings, the most serious ones first. If there are \
                          none, give an empty list. The person sees the whole list, so do not \
                          repeat the findings in your answer."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "findings": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": {"type": "string", "description": "What is wrong, in one short sentence"},
                                "detail": {"type": "string", "description": "Which input or state leads to it, what happens then, and how to fix it"},
                                "severity": {"enum": ["high", "medium", "low"]},
                                "path": {"type": "string", "description": "The file, as a path in the project"},
                                "line": {"type": "integer"},
                                "code": {"type": "string", "description": "The text of that one line, copied exactly"},
                            },
                            "required": ["title", "detail", "severity"],
                            "additionalProperties": false,
                        },
                    },
                },
                "required": ["findings"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let findings = parse::<Input>(input)?.findings;
        let title = match findings.len() {
            0 => "Review: nothing found".into(),
            1 => "Review: 1 finding".into(),
            count => format!("Review: {count} findings"),
        };
        let mut list = String::new();
        for (index, finding) in findings.iter().enumerate() {
            let severity = match finding.severity {
                Severity::High => "high",
                Severity::Medium => "medium",
                Severity::Low => "low",
            };
            let place = match (finding.path.as_deref().map(str::trim), finding.line) {
                (None | Some(""), _) => String::new(),
                (Some(path), None) => format!(" {path}"),
                (Some(path), Some(line)) => format!(" {path}:{line}"),
            };
            let title = finding.title.trim().replace('\n', " ");
            writeln!(list, "{}. [{severity}]{place}: {title}", index + 1).unwrap();
            for line in finding.detail.trim().lines() {
                writeln!(list, "   {line}").unwrap();
            }
        }
        if findings.is_empty() {
            list.push_str("Nothing found.\n");
        }
        Ok(Prepared {
            access: Access::Nothing,
            title,
            diff: None,
            action: Box::new(Show(list)),
        })
    }
}

#[async_trait]
impl Action for Show {
    async fn run(self: Box<Self>, _: &ToolContext, _: Running) -> ToolOutput {
        ToolOutput::ok(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    #[tokio::test]
    async fn the_list_names_each_place() {
        let findings = json!({"findings": [
            {"title": "Reads past the end", "detail": "With one point.\nStop earlier.", "severity": "high", "path": "a.rs", "line": 3, "code": "x"},
            {"title": "No test", "detail": "None.", "severity": "low"},
        ]});
        let project = Project::new(&[]);
        let output = project.call(&ReportFindings, findings).await;
        assert_eq!(
            output.text,
            "1. [high] a.rs:3: Reads past the end\n   With one point.\n   Stop earlier.\n\
             2. [low]: No test\n   None.\n"
        );
        let none = json!({"findings": []});
        assert_eq!(
            project.call(&ReportFindings, none).await.text,
            "Nothing found.\n"
        );
    }
}
