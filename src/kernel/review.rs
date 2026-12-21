//! Canonical structured review and arbiter contracts owned by the kernel.
//!
//! These Rust types and matching JSON Schemas back both standalone multi-model
//! review panels and the Mission / Kanban orchestration loop, keeping everyday
//! `task` / `spawn_agent` tool calls lean and Markdown-first.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewSeverity {
    Critical,
    High,
    Medium,
    Low,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewCategory {
    Bug,
    Security,
    Regression,
    Correctness,
    Performance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewConfidence {
    High,
    Medium,
    Low,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictKind {
    Approve,
    RequestChanges,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewFinding {
    pub severity: ReviewSeverity,
    pub category: ReviewCategory,
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_start: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_end: Option<u32>,
    pub title: String,
    pub evidence: String,
    pub repro_or_exploit: String,
    pub fix_hint: String,
    pub confidence: ReviewConfidence,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewVerdict {
    pub verdict: VerdictKind,
    pub summary: String,
    pub findings: Vec<ReviewFinding>,
    #[serde(default)]
    pub coverage_gaps: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArbiterAction {
    Approve,
    RequestChanges,
    Escalate,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArbiterFinding {
    pub severity: ReviewSeverity,
    pub category: ReviewCategory,
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_start: Option<u32>,
    pub title: String,
    pub rationale: String,
    pub fix_hint: String,
    #[serde(default)]
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DismissedFinding {
    pub title: String,
    pub reason: String,
    #[serde(default)]
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArbiterDecision {
    pub decision: ArbiterAction,
    pub summary: String,
    pub blocking_findings: Vec<ArbiterFinding>,
    #[serde(default)]
    pub advisory_findings: Vec<ArbiterFinding>,
    #[serde(default)]
    pub dismissed_findings: Vec<DismissedFinding>,
}

/// Opt-in schema for structured reviews, not ordinary reviewer tasks.
pub fn review_verdict_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "verdict": { "type": "string", "enum": ["approve", "request_changes"] },
            "summary": { "type": "string", "minLength": 1 },
            "findings": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "severity": { "type": "string", "enum": ["critical", "high", "medium", "low"] },
                        "category": { "type": "string", "enum": ["bug", "security", "regression", "correctness", "performance"] },
                        "file": { "type": "string", "minLength": 1 },
                        "line_start": { "type": "integer", "minimum": 1, "maximum": u32::MAX },
                        "line_end": { "type": "integer", "minimum": 1, "maximum": u32::MAX },
                        "title": { "type": "string", "minLength": 1 },
                        "evidence": { "type": "string", "minLength": 1 },
                        "repro_or_exploit": { "type": "string", "minLength": 1 },
                        "fix_hint": { "type": "string", "minLength": 1 },
                        "confidence": { "type": "string", "enum": ["high", "medium", "low"] }
                    },
                    "required": [
                        "severity",
                        "category",
                        "file",
                        "title",
                        "evidence",
                        "repro_or_exploit",
                        "fix_hint",
                        "confidence"
                    ],
                    "additionalProperties": false
                }
            },
            "coverage_gaps": {
                "type": "array",
                "items": { "type": "string" }
            }
        },
        "required": ["verdict", "summary", "findings"],
        "additionalProperties": false
    })
}

/// Opt-in schema for synthesis of a review panel's findings.
pub fn arbiter_decision_schema() -> Value {
    let arbiter_finding = json!({
        "type": "object",
        "properties": {
            "severity": { "type": "string", "enum": ["critical", "high", "medium", "low"] },
            "category": { "type": "string", "enum": ["bug", "security", "regression", "correctness", "performance"] },
            "file": { "type": "string", "minLength": 1 },
            "line_start": { "type": "integer", "minimum": 1, "maximum": u32::MAX },
            "title": { "type": "string", "minLength": 1 },
            "rationale": { "type": "string", "minLength": 1 },
            "fix_hint": { "type": "string", "minLength": 1 },
            "sources": { "type": "array", "items": { "type": "string" } }
        },
        "required": ["severity", "category", "file", "title", "rationale", "fix_hint"],
        "additionalProperties": false
    });
    json!({
        "type": "object",
        "properties": {
            "decision": { "type": "string", "enum": ["approve", "request_changes", "escalate"] },
            "summary": { "type": "string", "minLength": 1 },
            "blocking_findings": { "type": "array", "items": arbiter_finding },
            "advisory_findings": { "type": "array", "items": arbiter_finding },
            "dismissed_findings": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "minLength": 1 },
                        "reason": { "type": "string", "minLength": 1 },
                        "sources": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["title", "reason"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["decision", "summary", "blocking_findings"],
        "additionalProperties": false
    })
}

pub fn parse_review_verdict(raw: &str) -> anyhow::Result<ReviewVerdict> {
    let schema = serde_json::to_string(&review_verdict_schema())?;
    let clean = crate::kernel::delegation::extract_and_validate_json(&schema, raw)?;
    Ok(serde_json::from_str(&clean)?)
}

pub fn parse_arbiter_decision(raw: &str) -> anyhow::Result<ArbiterDecision> {
    let schema = serde_json::to_string(&arbiter_decision_schema())?;
    let clean = crate::kernel::delegation::extract_and_validate_json(&schema, raw)?;
    Ok(serde_json::from_str(&clean)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_verdict_schema_compiles_and_parses_fenced_json() {
        let raw = r#"```json
{
  "verdict": "request_changes",
  "summary": "Found one path traversal vulnerability.",
  "findings": [
    {
      "severity": "high",
      "category": "security",
      "file": "src/host/files.rs",
      "line_start": 42,
      "line_end": 49,
      "title": "Unchecked relative path join",
      "evidence": "Joins user input directly with Path::join without verifying containment.",
      "repro_or_exploit": "Pass '../../etc/passwd' to read outside workspace.",
      "fix_hint": "Canonicalize and verify starts_with(workspace_root).",
      "confidence": "high"
    }
  ],
  "coverage_gaps": []
}
```"#;
        let parsed = parse_review_verdict(raw).unwrap();
        assert_eq!(parsed.verdict, VerdictKind::RequestChanges);
        assert_eq!(parsed.findings.len(), 1);
        assert_eq!(parsed.findings[0].severity, ReviewSeverity::High);
        assert_eq!(parsed.findings[0].line_start, Some(42));
        let schema = review_verdict_schema().to_string();
        let overflow = raw.replace("42", "4294967296");
        assert!(crate::kernel::delegation::extract_and_validate_json(&schema, &overflow).is_err());
    }

    #[test]
    fn arbiter_decision_schema_compiles_and_validates_strictly() {
        let raw = r#"{
  "decision": "approve",
  "summary": "All single-model warnings were verified false positives.",
  "blocking_findings": [],
  "advisory_findings": [],
  "dismissed_findings": [
    {
      "title": "Possible null deref",
      "reason": "Option is checked at line 18 before unwrap.",
      "sources": ["bug:gpt-5.4"]
    }
  ]
}"#;
        let parsed = parse_arbiter_decision(raw).unwrap();
        assert_eq!(parsed.decision, ArbiterAction::Approve);
        assert!(parsed.blocking_findings.is_empty());
        assert_eq!(parsed.dismissed_findings.len(), 1);

        // Missing required fields must fail validation.
        assert!(parse_arbiter_decision(r#"{"decision":"approve"}"#).is_err());
    }
}
