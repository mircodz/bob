//! Markdown slash commands expand into ordinary user turns, never other commands.

use super::customizations::Catalog;
use crate::ui::commands::COMMANDS;
use anyhow::{bail, ensure, Context, Result};
use std::{collections::BTreeMap, path::Path};

const EXPANSION_LIMIT: usize = 64 * 1024;

#[derive(Debug, Default)]
pub struct CommandCatalog {
    pub commands: Vec<CustomCommand>,
    pub diagnostics: Vec<String>,
}

pub fn command_catalog(cwd: &Path) -> CommandCatalog {
    CommandCatalog::from(Catalog::discover(cwd))
}

impl From<Catalog> for CommandCatalog {
    fn from(catalog: Catalog) -> Self {
        let mut diagnostics = catalog.diagnostics;
        let mut commands = Vec::new();
        for (name, prompt) in catalog.prompts {
            let source = prompt.source.display();
            if reserved(&name) {
                diagnostics.push(format!("{source}: /{name} is a built-in command; skipped"));
                continue;
            }
            let blocked = if prompt.tools.is_some() {
                Some(format!(
                    "/{name}: per-prompt tools restrictions are not supported"
                ))
            } else {
                prompt
                    .agent
                    .filter(|a| !a.eq_ignore_ascii_case("agent"))
                    .map(|agent| format!("/{name}: cannot select agent '{agent}' for a prompt"))
            };
            if let Some(reason) = &blocked {
                diagnostics.push(format!("{source}: {reason}"));
            } else if let Some(model) = prompt.model {
                diagnostics.push(format!(
                    "{source}: /{name} uses the session model, not the prompt model '{model}'"
                ));
            }
            commands.push(CustomCommand {
                name,
                description: blocked.clone().unwrap_or(prompt.description),
                template: prompt.body,
                legacy: prompt.legacy,
                blocked,
            });
        }
        Self {
            commands,
            diagnostics,
        }
    }
}

fn reserved(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    COMMANDS.iter().any(|(verb, _)| verb[1..] == name)
        || matches!(
            name.as_str(),
            "quit"
                | "approve"
                | "deny"
                | "resolve"
                | "artifact"
                | "diff"
                | "settings"
                | "providers"
                | "pair"
        )
}

#[derive(Clone, Debug)]
pub struct CustomCommand {
    /// Command name WITHOUT the leading slash (e.g. "review").
    pub name: String,
    pub description: String,
    template: String,
    legacy: bool,
    blocked: Option<String>,
}

impl CustomCommand {
    /// `$ARGUMENTS` inserts the raw arguments; `$1`, `$2`, … use shell-style splitting.
    /// Missing positions expand to empty; arguments are appended only without placeholders.
    /// Prompt files additionally bind `${input:name:hint}` in first-use order.
    pub fn try_expand(&self, args: &str) -> Result<String> {
        if let Some(reason) = &self.blocked {
            bail!("{reason}");
        }
        let check_size = |size| {
            ensure!(
                size <= EXPANSION_LIMIT,
                "Expanded command exceeds 64 KiB; draft preserved"
            );
            Ok(())
        };
        check_size(args.len())?;
        let positional = split_arguments(args);
        let mut inputs = BTreeMap::new();
        if !self.legacy {
            for input in self.template.split("${input:").skip(1) {
                let (spec, _) = input.split_once('}').context("Unclosed prompt input")?;
                let (name, hint) = spec.split_once(':').unwrap_or((spec, ""));
                ensure!(!name.trim().is_empty(), "Prompt input needs a name");
                let next = inputs.len();
                let position = *inputs.entry(name).or_insert(next);
                if position >= positional.len() {
                    let hint = if hint.is_empty() {
                        String::new()
                    } else {
                        format!(" ({hint})")
                    };
                    bail!(
                        "/{}: missing input '{name}'{hint}; provide argument {}",
                        self.name,
                        position + 1
                    );
                }
            }
        }
        let mut out = String::new();
        let mut remaining = self.template.as_str();
        let mut references_args = false;
        while let Some(index) = remaining.find('$') {
            check_size(out.len() + index)?;
            out.push_str(&remaining[..index]);
            remaining = &remaining[index + 1..];
            if !inputs.is_empty() {
                if let Some(input) = remaining.strip_prefix("{input:") {
                    let (spec, rest) = input.split_once('}').context("Unclosed prompt input")?;
                    let name = spec.split_once(':').map_or(spec, |(name, _)| name);
                    out.push_str(if inputs.len() == 1 && positional.len() > 1 {
                        args
                    } else {
                        &positional[inputs[name]]
                    });
                    remaining = rest;
                    continue;
                }
            }
            if let Some(rest) = remaining.strip_prefix("ARGUMENTS") {
                if !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                    out.push_str(args);
                    remaining = rest;
                    references_args = true;
                    continue;
                }
            }
            let digits = remaining.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0 && !remaining.starts_with('0') {
                if let Ok(position) = remaining[..digits].parse::<usize>() {
                    if let Some(value) = positional.get(position - 1) {
                        out.push_str(value);
                    }
                }
                remaining = &remaining[digits..];
                references_args = true;
            } else {
                out.push('$');
            }
        }
        check_size(out.len() + remaining.len())?;
        out.push_str(remaining);
        if !references_args && inputs.len() > 1 && positional.len() > inputs.len() {
            bail!(
                "/{}: expected {} inputs; quote values containing spaces",
                self.name,
                inputs.len()
            );
        }
        if !references_args && inputs.is_empty() && !args.is_empty() {
            check_size(out.trim_end().len() + 2 + args.len())?;
            out = format!("{}\n\n{}", out.trim_end(), args);
        }
        Ok(out)
    }
}

fn split_arguments(args: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut quote = None;
    let mut started = false;
    let mut chars = args.chars().peekable();
    while let Some(ch) = chars.next() {
        if quote == Some('\'') {
            if ch == '\'' {
                quote = None;
            } else {
                part.push(ch);
            }
        } else if ch == '\\' {
            if quote.is_none()
                || chars
                    .peek()
                    .is_some_and(|c| matches!(c, '"' | '\\' | '$' | '`' | '\n'))
            {
                if let Some(next) = chars.next() {
                    if next != '\n' {
                        part.push(next);
                    }
                } else {
                    part.push(ch);
                }
            } else {
                part.push(ch);
            }
            started = true;
        } else if quote == Some('"') {
            if ch == '"' {
                quote = None;
            } else {
                part.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
            started = true;
        } else if ch.is_whitespace() {
            if started {
                parts.push(std::mem::take(&mut part));
                started = false;
            }
        } else {
            part.push(ch);
            started = true;
        }
    }
    if started {
        parts.push(part);
    }
    parts
}

pub(super) fn parse_command(text: &str) -> (String, String) {
    let trimmed = text.trim_start_matches(['\u{feff}']);
    if let Some(rest) = trimmed.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            let front = &rest[..end];
            let body = &rest[end + 4..]; // skip "\n---"
            let body = body.trim_start_matches('\n');
            let mut description = String::new();
            for line in front.lines() {
                if let Some(v) = line.trim().strip_prefix("description:") {
                    description = v.trim().trim_matches(['"', '\'']).to_string();
                }
            }
            return (description, body.trim().to_string());
        }
    }
    (String::new(), trimmed.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::test_support::TestDir;

    fn cmd(template: &str) -> CustomCommand {
        CustomCommand {
            name: "t".into(),
            description: String::new(),
            template: template.into(),
            legacy: true,
            blocked: None,
        }
    }

    #[test]
    fn expansion_is_one_pass_and_respects_quotes_and_multi_digit_positions() {
        for (case, template, args, expected) in [
            (
                "whole arguments",
                "Review $ARGUMENTS please",
                "src/x.rs",
                "Review src/x.rs please",
            ),
            ("positions", "$1 then $2", "a b", "a then b"),
            ("missing position", "$1 then $2", "a", "a then "),
            (
                "append without placeholders",
                "Do the thing.",
                "on foo",
                "Do the thing.\n\non foo",
            ),
            ("no arguments", "Do the thing.", "", "Do the thing."),
            (
                "whole arguments and quoted positions expand once",
                "$ARGUMENTS | $1 | $2",
                "'$2 literal' \"two words\"",
                "'$2 literal' \"two words\" | $2 literal | two words",
            ),
            (
                "multi-digit and missing positions",
                "$10 $1 $11",
                "1 2 3 4 5 6 7 8 9 ten",
                "ten 1 ",
            ),
            (
                "empty quotes and escaped spaces and quotes",
                "$1/$2/$3",
                "'' escaped\\ space \"a\\\"b\"",
                "/escaped space/a\"b",
            ),
            (
                "inserted placeholders are literal",
                "$1 $2",
                "'$ARGUMENTS' '$1'",
                "$ARGUMENTS $1",
            ),
            ("unicode", "$1", "你好", "你好"),
            (
                "placeholder suffixes remain literal",
                "$ARGUMENTS_suffix $ARGUMENTS2",
                "a",
                "$ARGUMENTS_suffix $ARGUMENTS2\n\na",
            ),
            ("zero position is literal", "$0 $01", "a", "$0 $01\n\na"),
            (
                "position overflow is missing",
                "$9999999999999999999999999999999999999999",
                "a",
                "",
            ),
            ("single quotes preserve backslashes", "$1", "'a\\b'", "a\\b"),
            (
                "double quotes preserve ordinary backslashes",
                "$1",
                "\"a\\b\"",
                "a\\b",
            ),
            (
                "adjacent quoted segments form one argument",
                "$1/$2",
                "pre\"two words\"post tail",
                "pretwo wordspost/tail",
            ),
        ] {
            assert_eq!(cmd(template).try_expand(args).unwrap(), expected, "{case}");
        }
    }

    #[test]
    fn prompt_inputs_bind_once_in_order_and_report_missing_values() {
        let prompt = |body| CustomCommand {
            legacy: false,
            ..cmd(body)
        };
        let review = prompt("${input:path} (${input:focus:what to check}) ${input:path}");
        assert_eq!(
            review.try_expand("'my file' '${input:path}'").unwrap(),
            "my file (${input:path}) my file"
        );
        let missing = review.try_expand("file").unwrap_err().to_string();
        assert!(missing.contains("focus") && missing.contains("what to check"));
        assert!(review.try_expand("one two three").is_err());
        assert!(prompt("${input:}").try_expand("x").is_err());
        assert!(prompt("${input:path").try_expand("x").is_err());
        assert_eq!(
            prompt("${input:topic}").try_expand("two words").unwrap(),
            "two words"
        );
        assert_eq!(
            cmd("${input:topic}").try_expand("x").unwrap(),
            "${input:topic}\n\nx"
        );
    }

    #[test]
    fn expansion_limit_counts_bytes_and_bounds_repeated_substitution() {
        let limit = "é".repeat(EXPANSION_LIMIT / 2);
        assert_eq!(cmd("$1").try_expand(&limit).unwrap(), limit);
        assert!(cmd("append").try_expand(&limit).is_err());
        assert!(cmd(&"$ARGUMENTS".repeat(1024)).try_expand(&limit).is_err());
        assert!(cmd("$1").try_expand(&(limit + "x")).is_err());
    }

    #[test]
    fn catalog_reserves_builtins_and_rejects_unavailable_modes_and_tool_limits() {
        let root = TestDir::new();
        std::fs::create_dir(root.join(".git")).unwrap();
        root.write(
            ".github/prompts/review.prompt.md",
            "---\nagent: agent\nmodel: example\n---\nReview ${input:path}",
        );
        root.write(
            ".bob/prompts/limited.prompt.md",
            "---\ntools: []\n---\nNo tools",
        );
        root.write(
            ".bob/prompts/ask.prompt.md",
            "---\nagent: ask\n---\nRead only",
        );
        root.write(
            ".bob/prompts/custom.prompt.md",
            "---\nagent: reviewer\n---\nDelegate",
        );
        for reserved in ["quit", "model", "approve", "settings"] {
            root.write(format!(".bob/commands/{reserved}.md"), "shadow");
        }
        let catalog = CommandCatalog::from(Catalog::discover_from(&root, None));
        assert_eq!(catalog.commands.len(), 4, "{catalog:?}");
        for command in catalog.commands {
            match command.name.as_str() {
                "review" => assert_eq!(command.try_expand("a").unwrap(), "Review a"),
                "limited" => assert!(command
                    .try_expand("")
                    .unwrap_err()
                    .to_string()
                    .contains("tools")),
                "ask" | "custom" => assert!(command
                    .try_expand("")
                    .unwrap_err()
                    .to_string()
                    .contains("agent")),
                _ => panic!("unexpected command {command:?}"),
            }
        }
        assert!(catalog
            .diagnostics
            .iter()
            .any(|d| d.contains("session model")));
        assert!(catalog.diagnostics.iter().any(|d| d.contains("/quit")));
    }

    #[test]
    fn nested_commands_override_ancestors_without_reading_siblings() {
        let root = TestDir::new();
        for directory in [
            ".git",
            ".bob/commands",
            "nested/.bob/commands",
            "sibling/.bob/commands",
            "personal/commands",
        ] {
            std::fs::create_dir_all(root.join(directory)).unwrap();
        }
        std::fs::write(root.join("personal/commands/review.md"), "personal").unwrap();
        std::fs::write(root.join(".bob/commands/review.md"), "root").unwrap();
        std::fs::write(root.join(".bob/commands/build.md"), "build").unwrap();
        std::fs::write(root.join("nested/.bob/commands/review.md"), "nearest").unwrap();
        std::fs::write(root.join("sibling/.bob/commands/leak.md"), "sibling").unwrap();
        let commands = CommandCatalog::from(Catalog::discover_from(
            &root.join("nested"),
            Some(&root.join("personal")),
        ))
        .commands;
        assert_eq!(
            commands
                .iter()
                .map(|command| (
                    command.name.as_str(),
                    command.description.as_str(),
                    command.template.as_str(),
                ))
                .collect::<Vec<_>>(),
            [
                ("build", "custom command (build.md)", "build"),
                ("review", "custom command (review.md)", "nearest"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn project_commands_reject_symlink_escape() {
        let base = TestDir::new();
        let root = base.join("repo");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".bob/commands")).unwrap();
        std::fs::write(base.join("outside.md"), "outside").unwrap();
        std::os::unix::fs::symlink(base.join("outside.md"), root.join(".bob/commands/leak.md"))
            .unwrap();
        assert!(CommandCatalog::from(Catalog::discover_from(&root, None))
            .commands
            .is_empty());
    }

    #[test]
    fn parses_frontmatter_description() {
        let (d, body) = parse_command("---\ndescription: Review a PR\n---\nReview $ARGUMENTS");
        assert_eq!(d, "Review a PR");
        assert_eq!(body, "Review $ARGUMENTS");
    }

    #[test]
    fn frontmatter_preserves_body_and_handles_bom_quotes_and_missing_fences() {
        for (text, description, body) in [
            ("\u{feff}---\ndescription: 'Review changes'\nignored: yes\n---\n\n  Review $1\n\nThen test.  \n", "Review changes", "Review $1\n\nThen test."),
            ("---\ndescription: \"Quoted description\"\n---\nPrompt", "Quoted description", "Prompt"),
            ("---\ntitle: not a description\n---\nPrompt", "", "Prompt"),
            ("---\ndescription: unfinished\nPrompt", "", "---\ndescription: unfinished\nPrompt"),
            ("  before\n---\ndescription: literal\n---\nafter  ", "", "before\n---\ndescription: literal\n---\nafter"),
            ("\u{feff}  Just a prompt  \n", "", "Just a prompt"),
            (" \n\t", "", ""),
        ] {
            assert_eq!(parse_command(text), (description.into(), body.into()), "{text:?}");
        }
    }

    #[test]
    fn argument_splitting_preserves_empty_words_and_shell_escape_rules() {
        for (args, expected) in [
            (" \t\n", vec![]),
            ("'' \"\" tail", vec!["", "", "tail"]),
            ("a\tb\nc", vec!["a", "b", "c"]),
            ("a\\\nb tail", vec!["ab", "tail"]),
            ("'a\\b' \"a\\b\"", vec!["a\\b", "a\\b"]),
            ("\"a\\$b\\`c\\\\d\"", vec!["a$b`c\\d"]),
            ("pre''\"two words\"post", vec!["pretwo wordspost"]),
            ("你好\u{2003}世界", vec!["你好", "世界"]),
        ] {
            assert_eq!(split_arguments(args), expected, "{args:?}");
        }
    }

    #[test]
    fn expansion_keeps_literal_dollars_and_only_trims_when_appending() {
        for (template, args, expected) in [
            ("cost $ and $HOME", "", "cost $ and $HOME"),
            ("cost $ and $HOME  \n", "extra", "cost $ and $HOME\n\nextra"),
            ("Keep whitespace  \n", "", "Keep whitespace  \n"),
            (
                "[$ARGUMENTS] [$1]",
                "  first   second  ",
                "[  first   second  ] [first]",
            ),
            ("$1/$1/$2/$3", "one two", "one/one/two/"),
            ("before $ARGUMENTS after", "", "before  after"),
            ("$ARGUMENTS!", "hello", "hello!"),
        ] {
            assert_eq!(
                cmd(template).try_expand(args).unwrap(),
                expected,
                "{template:?}"
            );
        }
    }
}
