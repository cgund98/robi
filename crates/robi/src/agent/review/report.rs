//! The report, and the one tool that hands it over.
//!
//! The child calls [`SubmitReview`] instead of writing prose, so the host can
//! check the report and the child can correct a bad one.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use robi_core::error::ToolError;
use robi_core::tool::{ApprovalDecision, Concurrency, Tool, ToolRun};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use super::target::Target;

/// Most findings in one report.
pub const MAX_FINDINGS: usize = 15;

/// Cap for the summary and for each finding's detail and suggestion.
const MAX_TEXT: usize = 4 * 1024;

/// Cap for a finding's title.
const MAX_TITLE: usize = 200;

pub const SUBMIT: &str = "submit_review";

/// Declared worst first, which is the order a report is sorted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Critical,
    Major,
    Minor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub severity: Severity,
    pub title: String,
    /// Relative to the project root, with forward slashes.
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Report {
    pub summary: String,
    pub findings: Vec<Finding>,
}

impl Report {
    /// Check the report against the project and put it in its stored form.
    fn check(mut self, root: &Path, target: &Target) -> Result<Self, String> {
        self.summary = text("summary", &self.summary, MAX_TEXT)?;
        if self.findings.len() > MAX_FINDINGS {
            return Err(format!(
                "{} findings is too many. Submit the {MAX_FINDINGS} that matter most.",
                self.findings.len()
            ));
        }
        for (index, finding) in self.findings.iter_mut().enumerate() {
            let at = |err: String| format!("finding {}: {err}", index + 1);
            finding.title = text("title", &finding.title, MAX_TITLE).map_err(at)?;
            finding.detail = text("detail", &finding.detail, MAX_TEXT).map_err(at)?;
            finding.suggestion = finding
                .suggestion
                .take()
                .filter(|suggestion| !suggestion.trim().is_empty())
                .map(|suggestion| text("suggestion", &suggestion, MAX_TEXT))
                .transpose()
                .map_err(at)?;
            finding.file = project_path(&finding.file).map_err(at)?;
            // A deleted file is in the change and not on disk.
            if !target.changes(&finding.file) && !root.join(&finding.file).exists() {
                return Err(at(format!("{} is not in the project", finding.file)));
            }
            if finding.line == Some(0) {
                finding.line = None;
            }
        }
        self.findings.sort_by_key(|finding| finding.severity);
        Ok(self)
    }
}

fn text(name: &str, value: &str, max: usize) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(format!("{name} is empty"));
    }
    if value.len() > max {
        return Err(format!("{name} is over {max} bytes. Shorten it."));
    }
    Ok(value.to_owned())
}

/// A relative path with no `..`, with a leading `./` dropped.
fn project_path(value: &str) -> Result<String, String> {
    let path = PathBuf::from(value.trim());
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            _ => {
                return Err(format!(
                    "file must be relative to the project root, without `..`: {value}"
                ))
            }
        }
    }
    if parts.is_empty() {
        return Err("file is empty".into());
    }
    Ok(parts.join("/"))
}

/// Where an accepted report lands, and the signal that one has.
#[derive(Default)]
pub struct Submission {
    report: Mutex<Option<Report>>,
    done: CancellationToken,
}

impl Submission {
    /// Resolves once a report is accepted.
    pub async fn accepted(&self) {
        self.done.cancelled().await;
    }

    pub fn take(&self) -> Option<Report> {
        self.report
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

pub struct SubmitReview {
    pub root: PathBuf,
    pub target: Arc<Target>,
    pub submission: Arc<Submission>,
}

#[async_trait]
impl Tool for SubmitReview {
    fn name(&self) -> &str {
        SUBMIT
    }

    fn description(&self) -> &str {
        "Submit the finished review. Call it once, when the review is complete: an accepted report ends the review. An empty findings list is a valid report. If the report is refused, fix what the error names and call it again."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "summary": {
                    "type": "string",
                    "description": "One to three sentences: the overall verdict, and anything you could not check."
                },
                "findings": {
                    "type": "array",
                    "description": "Problems in the change, at most 15. Empty when there are none.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "severity": {
                                "type": "string",
                                "enum": ["critical", "major", "minor"],
                                "description": "critical: data loss, a security hole, or broken for everyone. major: wrong behavior in a realistic case. minor: worth fixing, low impact."
                            },
                            "title": {"type": "string", "description": "The problem in a few words."},
                            "file": {"type": "string", "description": "Path relative to the project root."},
                            "line": {"type": "integer", "minimum": 1, "description": "Line in the current file, when there is one."},
                            "detail": {"type": "string", "description": "What goes wrong, when, and the evidence in the code. Plain text."},
                            "suggestion": {"type": "string", "description": "The fix, when you know it. Plain text."}
                        },
                        "required": ["severity", "title", "file", "detail"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["summary", "findings"],
            "additionalProperties": false
        })
    }

    fn concurrency(&self) -> Concurrency {
        Concurrency::Exclusive
    }

    async fn requires_approval(&self, _args: &Value) -> ApprovalDecision {
        ApprovalDecision::AllowImmediately
    }

    async fn execute(&self, args: Value, _run: ToolRun) -> Result<Value, ToolError> {
        let report: Report = serde_json::from_value(args)
            .map_err(|err| ToolError::InvalidArgs(format!("the report was refused: {err}")))?;
        let root = self.root.clone();
        let target = Arc::clone(&self.target);
        let report = crate::agent::blocking::call(move || report.check(&root, &target))
            .await
            .map_err(ToolError::Failed)?
            .map_err(|err| ToolError::InvalidArgs(format!("the report was refused: {err}")))?;
        *self
            .submission
            .report
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(report);
        self.submission.done.cancel();
        Ok(json!({"accepted": true}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::review::target::ChangedFile;

    fn target() -> Target {
        Target {
            base: "b".repeat(40),
            head: "h".repeat(40),
            commits: Vec::new(),
            files: vec![ChangedFile {
                path: "src/gone.rs".into(),
                added: Some(0),
                removed: Some(3),
            }],
            untracked: Vec::new(),
        }
    }

    fn finding(severity: Severity, file: &str) -> Finding {
        Finding {
            severity,
            title: "t".into(),
            file: file.into(),
            line: Some(0),
            detail: "d".into(),
            suggestion: Some("  ".into()),
        }
    }

    fn check(findings: Vec<Finding>) -> Result<Report, String> {
        Report {
            summary: "ok".into(),
            findings,
        }
        .check(Path::new("/nonexistent"), &target())
    }

    #[test]
    fn a_report_is_sorted_and_tidied() {
        let report = check(vec![
            finding(Severity::Minor, "src/gone.rs"),
            finding(Severity::Critical, "./src/gone.rs"),
        ])
        .unwrap();
        assert_eq!(report.findings[0].severity, Severity::Critical);
        assert_eq!(report.findings[0].file, "src/gone.rs");
        assert_eq!(report.findings[0].line, None);
        assert_eq!(report.findings[0].suggestion, None);
        assert!(check(Vec::new()).unwrap().findings.is_empty());
    }

    #[test]
    fn a_path_outside_the_project_or_unknown_to_it_is_refused() {
        for file in [
            "/etc/passwd",
            "../other/a.rs",
            "src/../../a.rs",
            "",
            "no.rs",
        ] {
            assert!(
                check(vec![finding(Severity::Major, file)]).is_err(),
                "{file}"
            );
        }
        let many = vec![finding(Severity::Minor, "src/gone.rs"); MAX_FINDINGS + 1];
        assert!(check(many).unwrap_err().contains("too many"));
    }
}
