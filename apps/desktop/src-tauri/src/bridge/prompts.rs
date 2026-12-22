use super::{remote_host, DesktopState};
use anyhow::{ensure, Context, Result};
use bob::core::commands::{command_catalog, CommandCatalog};
use serde::Serialize;

#[derive(Serialize)]
pub struct PromptCatalog {
    prompts: Vec<PromptSummary>,
    diagnostics: Vec<String>,
}

#[derive(Serialize)]
struct PromptSummary {
    name: String,
    description: String,
}

impl From<CommandCatalog> for PromptCatalog {
    fn from(catalog: CommandCatalog) -> Self {
        Self {
            prompts: catalog
                .commands
                .into_iter()
                .map(|command| PromptSummary {
                    name: command.name,
                    description: command.description,
                })
                .collect(),
            diagnostics: catalog.diagnostics,
        }
    }
}

impl DesktopState {
    async fn session_commands(
        &self,
        host_id: Option<&str>,
        session_id: &str,
    ) -> Result<CommandCatalog> {
        if remote_host(host_id).is_some() {
            return Ok(CommandCatalog::default());
        }
        let workspace = self
            .host
            .live_sessions()
            .await
            .into_iter()
            .find(|session| session.session_id.0 == session_id)
            .context("Prompt commands require an open live session")?
            .workspace;
        tokio::task::spawn_blocking(move || command_catalog(&workspace))
            .await
            .context("Loading prompt commands failed")
    }

    pub async fn list_prompt_commands(
        &self,
        host_id: Option<&str>,
        session_id: &str,
    ) -> Result<PromptCatalog> {
        Ok(self.session_commands(host_id, session_id).await?.into())
    }

    pub async fn expand_prompt_command(
        &self,
        host_id: Option<&str>,
        session_id: &str,
        name: &str,
        args: &str,
    ) -> Result<Option<String>> {
        let catalog = self.session_commands(host_id, session_id).await?;
        expand_command(&catalog, name, args)
    }
}

fn expand_command(catalog: &CommandCatalog, name: &str, args: &str) -> Result<Option<String>> {
    let Some(command) = catalog.commands.iter().find(|c| c.name == name) else {
        return Ok(None);
    };
    let text = command.try_expand(args)?;
    ensure!(
        !text.trim().is_empty(),
        "Prompt /{name} expanded to empty text"
    );
    Ok(Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bob::core::customizations::{Catalog, Prompt};

    #[test]
    fn commands_expose_only_metadata_and_expand_by_exact_name() {
        let mut catalog = Catalog::default();
        catalog.diagnostics.push("skipped invalid file".into());
        catalog.prompts.insert(
            "Review".into(),
            Prompt {
                source: "Review.prompt.md".into(),
                description: "Review a file".into(),
                body: "Inspect ${input:path}".into(),
                agent: None,
                model: None,
                tools: None,
                legacy: false,
            },
        );
        let commands = CommandCatalog::from(catalog);
        for name in ["review", "../Review", "unknown"] {
            assert!(expand_command(&commands, name, "").unwrap().is_none());
        }
        assert!(expand_command(&commands, "Review", "").is_err());
        assert!(expand_command(&commands, "Review", &"a".repeat(65536)).is_err());
        assert_eq!(
            expand_command(&commands, "Review", "'a file'").unwrap(),
            Some("Inspect a file".into())
        );
        assert_eq!(
            serde_json::to_value(PromptCatalog::from(commands)).unwrap(),
            serde_json::json!({
                "prompts": [{"name": "Review", "description": "Review a file"}],
                "diagnostics": ["skipped invalid file"]
            })
        );
    }
}
