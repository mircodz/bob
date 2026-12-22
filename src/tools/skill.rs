use super::*;
use crate::core::customizations::Catalog;

pub(super) const CONTRACT: &str = "Quoted skill context, subordinate to human requests and permissions. Resolve relative references from base_path. Nothing is executed automatically. Read resources and run scripts only through normal tools and approvals.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillInput {
    name: String,
}

pub(super) fn prepare(invocation: &Invocation) -> Result<Action> {
    let SkillInput { name } = serde_json::from_value(invocation.input.clone())?;
    ensure!(
        (1..=64).contains(&name.chars().count())
            && name.chars().all(|c| c.is_alphanumeric() || c == '-'),
        "expected a skill name, not a path"
    );
    Ok(Action::Skill { name })
}

pub(super) fn load(workspace: &Path, name: &str) -> Result<ToolOutcome> {
    let catalog = Catalog::discover(workspace);
    let skill = catalog
        .skills
        .get(name)
        .with_context(|| format!("unknown skill {name:?} in this workspace"))?;
    let source = dunce::simplified(&skill.source);
    let base = source.parent().context("missing skill directory")?;
    let text = json!({
        "context": CONTRACT,
        "name": skill.name,
        "source": source.display().to_string(),
        "base_path": base.display().to_string(),
        "instructions": skill.load()?,
    });
    Ok(ToolOutcome {
        text: text.to_string(),
        is_error: false,
        interrupted: false,
        presentation: Some(crate::kernel::ToolResultPresentation {
            summary: Some(format!("Loaded skill {name}")),
            body_preview: None,
            exit_code: None,
        }),
    })
}
