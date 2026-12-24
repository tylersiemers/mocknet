//! AGENTS.md as a skill, for agents that know MockNet only through MCP.

use rmcp::model::{
    Resource, ResourceContents, Skill, SkillFrontmatter, SkillResource, SkillResources,
};

/// Links in AGENTS.md lead to the other files from here, too.
pub const URI: &str = "skill://mocknet/SKILL.md";

const MARKDOWN: &str = "text/markdown";

macro_rules! file {
    ($path:literal) => {
        include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../", $path))
    };
}

/// Address, title and content. The build puts them into the program, because it
/// also runs without the repository.
const FILES: [(&str, &str, &str); 6] = [
    (URI, "How to use MockNet", file!("AGENTS.md")),
    (
        "skill://mocknet/CONTRIBUTING.md",
        "Contributing profiles",
        file!("CONTRIBUTING.md"),
    ),
    (
        "skill://mocknet/docs/api.md",
        "The REST API",
        file!("docs/api.md"),
    ),
    (
        "skill://mocknet/docs/profiles.md",
        "Writing profiles",
        file!("docs/profiles.md"),
    ),
    (
        "skill://mocknet/docs/faults.md",
        "Faults and delays",
        file!("docs/faults.md"),
    ),
    (
        "skill://mocknet/docs/mcp.md",
        "The MCP server",
        file!("docs/mcp.md"),
    ),
];

pub struct BundledSkill {
    entry: Skill,
}

impl BundledSkill {
    pub fn new() -> Self {
        // A test makes sure that the frontmatter is valid.
        let frontmatter = frontmatter(FILES[0].2).unwrap_or(SkillFrontmatter::new("mocknet", ""));
        let files = FILES.map(|(uri, _, text)| SkillResource::from_bytes(uri, text.as_bytes()));
        let entry = Skill::new(URI, frontmatter, SkillResources::Files(files.into()));
        Self { entry }
    }

    pub fn entry(&self) -> Skill {
        self.entry.clone()
    }

    pub fn resources(&self) -> Vec<Resource> {
        let resource = |(uri, title, text): (&str, &str, &str)| {
            let name = uri.rsplit('/').next().unwrap_or(uri);
            let mut resource = Resource::new(uri, name)
                .with_title(title)
                .with_mime_type(MARKDOWN);
            resource.size = Some(text.len() as u64);
            resource
        };
        FILES.map(resource).into()
    }

    pub fn read(&self, uri: &str) -> Option<ResourceContents> {
        let (uri, _, text) = FILES.into_iter().find(|file| file.0 == uri)?;
        Some(ResourceContents::text(text, uri).with_mime_type(MARKDOWN))
    }
}

/// The YAML between the `---` lines at the top.
fn frontmatter(text: &str) -> Option<SkillFrontmatter> {
    let (yaml, _) = text.strip_prefix("---\n")?.split_once("\n---\n")?;
    serde_saphyr::from_str(yaml).ok()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

    #[test]
    fn agents_md_is_a_valid_skill() {
        let frontmatter = frontmatter(FILES[0].2).expect("valid frontmatter");
        assert_eq!(frontmatter.name, "mocknet");
        assert!((1..=1024).contains(&frontmatter.description.len()));
        BundledSkill::new().entry().validate().unwrap();
    }

    #[test]
    fn the_skill_contains_every_document_that_agents_md_links_to() {
        for link in FILES[0].2.split("](").skip(1) {
            let link = link.split([')', '#']).next().unwrap();
            if !link.contains("://") {
                let uri = format!("skill://mocknet/{link}");
                assert!(BundledSkill::new().read(&uri).is_some(), "{link}");
            }
        }
    }

    /// Links instead of copies, so that nothing can drift apart.
    #[test]
    fn the_skill_folders_lead_to_agents_md() {
        for folder in [".claude/skills/mocknet", ".agents/skills/mocknet"] {
            let folder = Path::new(ROOT).join(folder);
            let text = std::fs::read_to_string(folder.join("SKILL.md")).unwrap();
            assert_eq!(text, FILES[0].2);
            assert!(folder.join("CONTRIBUTING.md").exists());
            assert!(folder.join("docs/profiles.md").exists());
        }
    }
}
