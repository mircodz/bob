pub(crate) mod dsl;
mod input;
mod params;
mod runtime;
pub(crate) mod schema;
mod validation;

#[cfg(test)]
mod primitive_tests;
#[cfg(test)]
mod runtime_tests;

use crate::{EffectClass, ToolDescriptor};
#[cfg(test)]
pub(crate) use runtime::CLEANUP_SQL;
pub(crate) use runtime::{cleanup, execute, fail, SCHEMA};

pub(crate) fn tools() -> Vec<ToolDescriptor> {
    vec![ToolDescriptor {
        spec: bob_types::ToolSpec {
            name: "workflow".into(),
            description: GUIDANCE.into(),
            input_schema: input::schema(),
        },
        effect: EffectClass::Read,
    }]
}

const GUIDANCE: &str = r#"Run a durable structured pipeline with `steps` (`agent`, `fan_out`, `parallel`, `loop`, `conditional`) or canned `shape` (`fan_out`, `map_reduce`, `loop`). Use direct tools for small tasks; use workflows for repeated structured work or explicit stage dependencies.

Children start with fresh contexts and cannot delegate; supply self-contained instructions, paths, constraints, and inputs. Reference outputs via `$step.field`; interpolate prompts with `{$step.field}` and fan-out `{item}` or `{item.field}`. Supply an output `schema` whenever later steps read fields or booleans (schemas validate actual output; they never repair or retry). Normal edit/shell tools remain available under existing permissions; `read_only` is opt-in.

Workspace & limits: children share the workspace, so assign non-overlapping file ownership and one single-owner verification step after edits settle. Optional `max_concurrency` (1..64, default 64) caps active workflow children (waiting/stopping slots count; it does not isolate files). Static caps: 256 operations, 16 nesting levels, 256 fan-out items, loop cap 1..20, max 1024 admitted children.

Conditionals: `if` must resolve to an actual boolean (never a truthy string). The chosen branch is persisted before child admission and never reevaluated. Missing `else` is a no-op. Result shape is `{branch: "then"|"else", output: {...}}`; reference `$decision.output.step.field`.

Loops: each pass starts from enclosing scope, not prior-pass outputs — inspect current files rather than assuming carry-state. Pipeline loops report `_iterations` and `_stop_reason` (`condition_met`, `max_rounds`, `failed`); finder shapes report `termination_reason` (`dry`, `max_rounds`, `failed`). Dependents do not run after failure; cancellation retains partial outcomes and never replays unknown effects.

Discovery, bounded edits, then single-owner verification:
{"max_concurrency":2,"steps":[{"id":"discover","agent":{"prompt":"Identify independent files needing the requested fix. Return each owned file once; do not edit.","schema":{"type":"object","required":["files"],"properties":{"files":{"type":"array","items":{"type":"string"},"maxItems":256,"uniqueItems":true}}}}},{"id":"edit","fan_out":{"over":"$discover.files","prompt":"Implement the requested fix only in {item}. Own only that file; do not change other files or run workspace-wide checks."}},{"id":"verify","agent":{"prompt":"You are the sole workspace-wide verification owner. All editors settled. Run the relevant checks and report failures. Editor reports: {$edit}"}}]}

Parallel read-only review:
{"read_only":true,"max_concurrency":2,"steps":[{"id":"review","parallel":{"branches":{"correctness":{"agent":{"prompt":"Review the specified diff for concrete correctness regressions. Do not edit."}},"security":{"agent":{"prompt":"Review the specified diff for security regressions. Do not edit."}}}}}]}

Conditional repair:
{"max_concurrency":1,"steps":[{"id":"check","agent":{"prompt":"Check the requested behavior; return needs_repair and evidence.","schema":{"type":"object","required":["needs_repair","evidence"],"properties":{"needs_repair":{"type":"boolean"},"evidence":{"type":"string"}}}}},{"id":"decision","conditional":{"if":"$check.needs_repair","then":[{"id":"repair","agent":{"prompt":"Own the affected files exclusively and repair this confirmed problem: {$check.evidence}"}}]}}]}

Bounded fix/check loop:
{"max_concurrency":1,"steps":[{"id":"cycle","loop":{"max":3,"steps":[{"id":"fix","agent":{"prompt":"Inspect current files, reproduce remaining failures, and fix only the assigned area. You own these edits; no other writer runs concurrently."}},{"id":"check","agent":{"prompt":"You alone own workspace verification. Check the current files after this fix: {$fix}. Return ok only when all required checks pass.","schema":{"type":"object","required":["ok"],"properties":{"ok":{"type":"boolean"}}}}}],"until":"$check.ok"}}]}"#;
