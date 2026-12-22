//! Copilot profiles, Agent Skills, and prompt files share one workspace search order.
use super::project_context::ProjectContext;
use crate::native_fs::{self, Directory, EntryKind};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

const FILE_LIMIT: usize = 64 * 1024;
const HEADER_LIMIT: usize = 16 * 1024;
const ENTRY_LIMIT: usize = 512;
const TOTAL_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    pub description: String,
    pub source: PathBuf,
    pub body: String,
    pub model: Option<String>,
    pub tools: Option<Vec<String>>,
    pub read_only: bool,
    pub reasoning: Option<String>,
    pub disable_model_invocation: bool,
    pub user_invocable: bool,
    pub skills: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub source: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Prompt {
    pub source: PathBuf,
    pub description: String,
    pub body: String,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub tools: Option<Vec<String>>,
    pub legacy: bool,
}

#[derive(Debug, Default)]
pub struct Catalog {
    pub agents: BTreeMap<String, Agent>,
    pub prompts: BTreeMap<String, Prompt>,
    pub skills: BTreeMap<String, Skill>,
    pub diagnostics: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Header {
    name: Option<String>,
    description: String,
    #[serde(deserialize_with = "tool_list")]
    tools: Option<Vec<String>>,
    #[serde(alias = "read_only")]
    read_only: bool,
    model: Option<String>,
    reasoning: Option<String>,
    disable_model_invocation: Option<bool>,
    infer: Option<bool>,
    user_invocable: Option<bool>,
    skills: Vec<String>,
    agents: Option<Vec<String>>,
    compatibility: Option<String>,
    #[serde(alias = "mode")]
    agent: Option<String>,
    argument_hint: Option<String>,
}

// Missing is unrestricted, but an empty list means *no* tools. Never turn an
// invalid restriction (including an explicit null) into an omitted one.
fn tool_list<'de, D: Deserializer<'de>>(de: D) -> Result<Option<Vec<String>>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Tools {
        List(Vec<String>),
        Csv(String),
    }
    let tools = match Tools::deserialize(de)? {
        Tools::List(tools) => tools,
        Tools::Csv(csv) => csv.split(',').map(str::trim).map(str::to_owned).collect(),
    };
    Ok(Some(tools))
}

fn read_source(path: &Path, header_only: bool) -> Result<Vec<u8>> {
    let (dir, file) = native_fs::open_regular(path)?;
    let identity = native_fs::identity(&file)?;
    ensure!(
        file.metadata()?.len() <= FILE_LIMIT as u64,
        "file exceeds {FILE_LIMIT} bytes"
    );
    let mut bytes = Vec::new();
    if header_only {
        let mut reader = BufReader::new(file.take((HEADER_LIMIT + 1) as u64));
        loop {
            let start = bytes.len();
            if reader.read_until(b'\n', &mut bytes)? == 0 || (start != 0 && fence(&bytes[start..]))
            {
                break;
            }
        }
    } else {
        file.take((FILE_LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    }
    ensure!(bytes.len() <= FILE_LIMIT, "file exceeds {FILE_LIMIT} bytes");
    let current = dir.open_file(path.file_name().context("missing file name")?)?;
    ensure!(
        native_fs::identity(&current)? == identity,
        "file changed while loading"
    );
    dir.verify()?;
    Ok(bytes)
}

fn fence(line: &[u8]) -> bool {
    matches!(line, b"---\n" | b"---\r\n" | b"---")
}

fn parse(bytes: &[u8]) -> Result<(Header, &[u8])> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut lines = bytes.split_inclusive(|b| *b == b'\n');
    let Some(first) = lines.next().filter(|line| fence(line)) else {
        return Ok((Header::default(), bytes));
    };
    let mut pos = first.len();
    for line in lines {
        ensure!(
            pos + line.len() <= HEADER_LIMIT,
            "frontmatter exceeds {HEADER_LIMIT} bytes"
        );
        if fence(line) {
            let yaml = std::str::from_utf8(&bytes[first.len()..pos])?;
            let header = if yaml.trim().is_empty() {
                Header::default()
            } else {
                serde_saphyr::from_str(yaml).context("invalid YAML frontmatter")?
            };
            return Ok((header, &bytes[pos + line.len()..]));
        }
        pos += line.len();
    }
    anyhow::bail!("missing closing --- within {HEADER_LIMIT} bytes")
}

impl Skill {
    fn from_header(source: PathBuf, header: Header) -> Result<Self> {
        let name = header.name.context("skill name required")?;
        ensure!(
            (1..=64).contains(&name.chars().count())
                && name
                    .chars()
                    .all(|c| c.is_lowercase() || c.is_ascii_digit() || c == '-')
                && !name.starts_with('-')
                && !name.ends_with('-')
                && !name.contains("--"),
            "invalid skill name"
        );
        ensure!(
            source.parent().and_then(Path::file_name) == Some(name.as_ref()),
            "skill name must match its directory"
        );
        ensure!(
            header
                .compatibility
                .is_none_or(|s| s.chars().count() <= 500),
            "skill compatibility exceeds 500 characters"
        );
        let description = header.description.trim().to_owned();
        ensure!(
            (1..=1024).contains(&description.chars().count()),
            "skill description must have 1–1024 characters"
        );
        Ok(Self {
            name,
            description,
            source,
        })
    }

    pub fn load(&self) -> Result<String> {
        let bytes = read_source(&self.source, false)?;
        let (header, body) = parse(&bytes)?;
        let current = Self::from_header(self.source.clone(), header)?;
        ensure!(
            current.name == self.name && current.description == self.description,
            "skill metadata changed; rediscover skills"
        );
        Ok(std::str::from_utf8(body)?.trim().to_owned())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Agent,
    Skill,
    Prompt,
    Command,
}

impl Catalog {
    pub fn discover(cwd: &Path) -> Self {
        Self::discover_from(cwd, super::bob_home_dir().as_deref())
    }

    pub fn discover_from(cwd: &Path, bob_home: Option<&Path>) -> Self {
        let mut catalog = Self::default();
        let mut scopes = Vec::new();
        if let Some(home) = bob_home.and_then(|p| p.canonicalize().ok()) {
            scopes.push((home, true));
        }
        match ProjectContext::discover(cwd) {
            Ok(project) => {
                for dir in project.directories() {
                    scopes.push((dir.join(".github"), false));
                    scopes.push((dir.join(".bob"), true));
                }
            }
            Err(err) => catalog
                .diagnostics
                .push(format!("{}: {err}", cwd.display())),
        }
        let mut remaining = ENTRY_LIMIT;
        let mut budget = TOTAL_LIMIT;
        for (scope, bob) in scopes {
            if !scope.exists() {
                continue;
            }
            for (folder, kind) in [
                ("agents", Kind::Agent),
                ("skills", Kind::Skill),
                ("prompts", Kind::Prompt),
                ("commands", Kind::Command),
            ] {
                if kind == Kind::Command && !bob {
                    continue;
                }
                let path = scope.join(folder);
                if !path.exists() {
                    continue;
                }
                let result =
                    Directory::open(&path).and_then(|dir| dir.entries(remaining + 1, || false));
                let mut entries = match result {
                    Ok(listing) if !listing.truncated && listing.entries.len() <= remaining => {
                        listing.entries
                    }
                    Ok(_) => {
                        catalog.diagnostics.push(format!(
                            "{}: customization limit of {ENTRY_LIMIT} entries exceeded",
                            path.display()
                        ));
                        return catalog;
                    }
                    Err(err) => {
                        catalog
                            .diagnostics
                            .push(format!("{}: {err}", path.display()));
                        continue;
                    }
                };
                remaining -= entries.len();
                entries.sort_by(|a, b| a.name.cmp(&b.name));
                for entry in entries {
                    let Some(name) = entry.name.to_str() else {
                        continue;
                    };
                    let mut source = path.join(name);
                    let key = match kind {
                        Kind::Skill => {
                            if entry.kind == EntryKind::File {
                                continue;
                            }
                            source.push("SKILL.md");
                            if !source.exists() {
                                continue;
                            }
                            Some(name)
                        }
                        Kind::Agent => name
                            .strip_suffix(".agent.md")
                            .or_else(|| name.strip_suffix(".md")),
                        Kind::Prompt => name.strip_suffix(".prompt.md"),
                        Kind::Command => name.strip_suffix(".md"),
                    };
                    let Some(key) = key else { continue };
                    if let Err(err) = catalog.add(kind, key, &source, &mut budget) {
                        // A broken local profile must not silently launch a broader inherited one.
                        if kind == Kind::Agent {
                            catalog.agents.remove(key);
                        }
                        catalog
                            .diagnostics
                            .push(format!("{}: {err}", source.display()));
                    }
                }
            }
        }
        catalog
    }

    fn add(&mut self, kind: Kind, key: &str, path: &Path, budget: &mut usize) -> Result<()> {
        let bytes = read_source(path, kind == Kind::Skill)?;
        ensure!(
            bytes.len() <= *budget,
            "catalog exceeds {TOTAL_LIMIT} bytes"
        );
        *budget -= bytes.len();
        let source = path.to_owned();
        let (mut header, body) = if kind == Kind::Command {
            let (description, body) = super::commands::parse_command(std::str::from_utf8(&bytes)?);
            (
                Header {
                    description,
                    ..Default::default()
                },
                body,
            )
        } else {
            let (header, body) = parse(&bytes)?;
            if kind == Kind::Skill {
                let skill = Skill::from_header(source, header)?;
                if let Some(old) = self.skills.insert(key.into(), skill) {
                    self.shadow(path, &old.source);
                }
                return Ok(());
            }
            (header, std::str::from_utf8(body)?.trim().to_owned())
        };
        if kind == Kind::Agent {
            validate_id(key)?;
            ensure!(
                !matches!(key, "general-purpose" | "reviewer"),
                "agent ID is reserved"
            );
            ensure!(
                !header.description.trim().is_empty(),
                "agent description required"
            );
            ensure!(
                body.chars().count() <= 30_000,
                "agent prompt exceeds 30000 characters"
            );
            ensure!(
                header
                    .agents
                    .is_none_or(|ids| ids.iter().any(|id| id == "*")),
                "agent-specific delegation lists are not supported"
            );
            let agent = Agent {
                source,
                body,
                name: header.name.unwrap_or_else(|| key.into()),
                description: header.description,
                model: header.model,
                tools: header.tools,
                reasoning: header.reasoning,
                skills: header.skills,
                read_only: header.read_only,
                disable_model_invocation: header
                    .disable_model_invocation
                    .unwrap_or(header.infer == Some(false)),
                user_invocable: header.user_invocable.unwrap_or(true),
            };
            if let Some(old) = self.agents.insert(key.into(), agent) {
                self.shadow(path, &old.source);
            }
        } else {
            let legacy = kind == Kind::Command;
            let name = header.name.unwrap_or_else(|| key.into());
            if !legacy {
                validate_id(&name)?;
            }
            if header.description.trim().is_empty() {
                header.description = if legacy {
                    format!("custom command ({key}.md)")
                } else {
                    format!("prompt ({key}.prompt.md)")
                };
            }
            if let Some(hint) = header.argument_hint {
                header.description.push_str(&format!(" — {hint}"));
            }
            let prompt = Prompt {
                source,
                body,
                legacy,
                description: header.description,
                agent: header.agent,
                model: header.model,
                tools: header.tools,
            };
            if let Some(old) = self.prompts.insert(name, prompt) {
                self.shadow(path, &old.source);
            }
        }
        Ok(())
    }

    fn shadow(&mut self, path: &Path, old: &Path) {
        self.diagnostics
            .push(format!("{} overrides {}", path.display(), old.display()));
    }
}

fn validate_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')),
        "invalid customization identifier {id:?}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::test_support::TestDir;

    #[test]
    fn both_directories_accept_the_same_profiles_skills_and_prompts() {
        for scope in [".github", ".bob"] {
            let dir = TestDir::new();
            dir.write(".git", "gitdir: ../not-followed");
            dir.write(format!("{scope}/agents/check.agent.md"), "---\r\nname: Project Reviewer\r\ndescription: >-\r\n  Check\r\n  changes\r\ntools: [read, search]\r\nuser-invocable: false\r\n---\r\nReview only.");
            dir.write(format!("{scope}/agents/plan.md"), "---\ndescription: Make a plan\ntools: read, search\ninfer: false\ndisable-model-invocation: false\n---\nPlan.");
            dir.write(format!("{scope}/skills/pdf-processing/SKILL.md"), "---\nname: pdf-processing\ndescription: Extract PDF text.\nmetadata:\n  author: example-org\nallowed-tools: Bash\n---\nRead the PDF.");
            dir.write(format!("{scope}/prompts/sample.prompt.md"), "\u{feff}---\nname: document-api\nargument-hint: API name\n---\nDocument ${input:api}.");
            let catalog = Catalog::discover_from(&dir.0, None);
            assert!(catalog.diagnostics.is_empty(), "{:?}", catalog.diagnostics);
            let checker = &catalog.agents["check"];
            assert_eq!(checker.name, "Project Reviewer");
            assert_eq!(checker.description, "Check changes");
            assert_eq!(checker.body, "Review only.");
            assert!(!checker.user_invocable);
            assert_eq!(checker.tools.as_ref().unwrap(), &["read", "search"]);
            assert_eq!(checker.tools, catalog.agents["plan"].tools);
            assert!(!catalog.agents["plan"].disable_model_invocation);
            assert_eq!(
                catalog.skills["pdf-processing"].load().unwrap(),
                "Read the PDF."
            );
            assert_eq!(
                catalog.prompts["document-api"].body,
                "Document ${input:api}."
            );
        }
    }

    #[test]
    fn nearest_scope_wins_without_crossing_worktree_boundary() {
        let dir = TestDir::new();
        dir.write(".bob/prompts/outside.prompt.md", "not in repo");
        dir.write("repo/.git", "gitdir: elsewhere");
        dir.write("personal/prompts/run.prompt.md", "personal");
        dir.write("repo/.github/prompts/run.prompt.md", "github");
        dir.write("repo/.bob/prompts/run.prompt.md", "bob");
        dir.write("repo/sub/.github/prompts/run.prompt.md", "nested");
        let root = dir.0.join("repo");
        let catalog = Catalog::discover_from(&root, Some(&dir.0.join("personal")));
        assert_eq!(catalog.prompts.len(), 1);
        assert_eq!(catalog.prompts["run"].body, "bob");
        assert_eq!(catalog.diagnostics.len(), 2);
        assert_eq!(
            Catalog::discover_from(&root.join("sub"), None).prompts["run"].body,
            "nested"
        );
    }

    #[test]
    fn invalid_files_do_not_hide_valid_siblings_or_allow_invalid_tool_lists() {
        let dir = TestDir::new();
        dir.write(".git", "");
        for (id, value) in [
            ("bad", "[unclosed"),
            ("invalid", "null"),
            ("none", "[]"),
            ("reviewer", "[]"),
        ] {
            dir.write(
                format!(".bob/agents/{id}.md"),
                format!("---\ndescription: test\ntools: {value}\n---\nRun"),
            );
        }
        dir.write(
            ".github/skills/bad--name/SKILL.md",
            "---\nname: bad--name\ndescription: invalid\n---\nignored",
        );
        dir.write(
            ".github/skills/mismatch/SKILL.md",
            "---\nname: other\ndescription: invalid\n---\nignored",
        );
        dir.write(
            ".github/prompts/large.prompt.md",
            vec![b'x'; FILE_LIMIT + 1],
        );
        let catalog = Catalog::discover_from(&dir.0, None);
        assert_eq!(catalog.agents.len(), 1, "{catalog:?}");
        assert_eq!(catalog.agents["none"].tools, Some(vec![]));
        assert!(catalog.skills.is_empty() && catalog.prompts.is_empty());
        assert_eq!(catalog.diagnostics.len(), 6, "{catalog:?}");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_followed_even_at_skill_activation() {
        use std::os::unix::fs::symlink;
        let dir = TestDir::new();
        dir.write(".git", "");
        let outside = dir.write(
            "other/check.agent.md",
            "---\ndescription: external\n---\nOutside",
        );
        let skill = dir.write(
            ".bob/skills/abc/SKILL.md",
            "---\nname: abc\ndescription: Test\n---\nInstructions",
        );
        symlink(outside.parent().unwrap(), dir.0.join(".bob/agents")).unwrap();
        let catalog = Catalog::discover_from(&dir.0, None);
        assert!(catalog.agents.is_empty());
        std::fs::rename(&skill, dir.0.join("moved")).unwrap();
        symlink(dir.0.join("moved"), skill).unwrap();
        assert!(catalog.skills["abc"].load().is_err());
    }
}
