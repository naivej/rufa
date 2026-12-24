//! Compile-time bundled Agent Skill served via SEP-2640 (`io.modelcontextprotocol/skills`).

use std::sync::OnceLock;

use rmcp::{
    ErrorData,
    model::{
        CacheScope, DIRECTORY_MIME_TYPE, GetSkillResult, ListResourcesResult, ListSkillsResult,
        ReadResourceDirectoryResult, ReadResourceResponse, ReadResourceResult, Resource,
        ResourceContents, ResultType, Skill, SkillFrontmatter, SkillResource, SkillResources,
    },
};

const SKILL_ROOT: &str = "skill://use-rufa";
const SKILL_URI: &str = "skill://use-rufa/SKILL.md";
const REFERENCES_DIR: &str = "skill://use-rufa/references";
const REFERENCES_PREFIX: &str = "skill://use-rufa/references/";
const CACHE_TTL_MS: u64 = 3_600_000;

struct BundledFile {
    uri: &'static str,
    name: &'static str,
    mime_type: &'static str,
    bytes: &'static [u8],
}

impl BundledFile {
    fn to_resource(&self) -> Resource {
        let mut resource = Resource::new(self.uri, self.name);
        resource.mime_type = Some(self.mime_type.to_owned());
        resource.size = Some(self.bytes.len() as u64);
        resource
    }
}

const FILES: &[BundledFile] = &[
    BundledFile {
        uri: SKILL_URI,
        name: "SKILL.md",
        mime_type: "text/markdown",
        bytes: include_bytes!("../../skills/use-rufa/SKILL.md"),
    },
    BundledFile {
        uri: "skill://use-rufa/references/fitting-craft.md",
        name: "fitting-craft.md",
        mime_type: "text/markdown",
        bytes: include_bytes!("../../skills/use-rufa/references/fitting-craft.md"),
    },
    BundledFile {
        uri: "skill://use-rufa/references/glossary.md",
        name: "glossary.md",
        mime_type: "text/markdown",
        bytes: include_bytes!("../../skills/use-rufa/references/glossary.md"),
    },
    BundledFile {
        uri: "skill://use-rufa/references/pyfa-and-esi.md",
        name: "pyfa-and-esi.md",
        mime_type: "text/markdown",
        bytes: include_bytes!("../../skills/use-rufa/references/pyfa-and-esi.md"),
    },
];

fn cache_hints(current: bool) -> (Option<u64>, Option<CacheScope>) {
    (
        current.then_some(CACHE_TTL_MS),
        current.then_some(CacheScope::Public),
    )
}

fn parse_frontmatter(markdown: &str) -> SkillFrontmatter {
    let rest = markdown
        .strip_prefix("---\r\n")
        .or_else(|| markdown.strip_prefix("---\n"))
        .expect("SKILL.md must begin with YAML frontmatter");
    let end = rest
        .find("\n---")
        .expect("SKILL.md must terminate YAML frontmatter");
    let header = &rest[..end];
    let mut name = None;
    let mut description = None;
    for line in header.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(value) = line.strip_prefix("name:") {
            name = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("description:") {
            description = Some(value.trim().to_owned());
        }
    }
    SkillFrontmatter::new(
        name.expect("SKILL.md frontmatter requires name"),
        description.expect("SKILL.md frontmatter requires description"),
    )
}

fn bundled_skill() -> &'static Skill {
    static SKILL: OnceLock<Skill> = OnceLock::new();
    SKILL.get_or_init(|| {
        let markdown = std::str::from_utf8(FILES[0].bytes).expect("SKILL.md must be UTF-8");
        let frontmatter = parse_frontmatter(markdown);
        let resources = FILES
            .iter()
            .map(|file| SkillResource::from_bytes(file.uri, file.bytes))
            .collect();
        let skill = Skill::new(SKILL_URI, frontmatter, SkillResources::Files(resources));
        skill.validate().expect("bundled use-rufa skill is valid");
        skill
    })
}

pub(super) fn list_skills(current: bool) -> ListSkillsResult {
    let (ttl_ms, cache_scope) = cache_hints(current);
    let mut result = ListSkillsResult::with_all_items(vec![bundled_skill().clone()]);
    result.result_type = Some(ResultType::COMPLETE);
    result.ttl_ms = ttl_ms;
    result.cache_scope = cache_scope;
    result
}

pub(super) fn get_skill(uri: &str, current: bool) -> Result<GetSkillResult, ErrorData> {
    if uri == SKILL_URI {
        let (ttl_ms, cache_scope) = cache_hints(current);
        let mut result = GetSkillResult::new(bundled_skill().clone());
        result.ttl_ms = ttl_ms;
        result.cache_scope = cache_scope;
        Ok(result)
    } else {
        Err(ErrorData::invalid_params(
            format!("Unknown skill URI: {uri}"),
            None,
        ))
    }
}

pub(super) fn list_resources(current: bool) -> ListResourcesResult {
    let (ttl_ms, cache_scope) = cache_hints(current);
    let resources = FILES.iter().map(BundledFile::to_resource).collect();
    let mut result = ListResourcesResult::with_all_items(resources);
    result.result_type = Some(ResultType::COMPLETE);
    result.ttl_ms = ttl_ms;
    result.cache_scope = cache_scope;
    result
}

pub(super) fn read_resource(uri: &str, current: bool) -> Result<ReadResourceResponse, ErrorData> {
    let Some(file) = FILES.iter().find(|file| file.uri == uri) else {
        return Err(ErrorData::resource_not_found(
            format!("Unknown resource URI: {uri}"),
            None,
        ));
    };
    let text = std::str::from_utf8(file.bytes).map_err(|error| {
        ErrorData::internal_error(format!("Invalid UTF-8 resource: {error}"), None)
    })?;
    let contents = ResourceContents::TextResourceContents {
        uri: file.uri.to_owned(),
        mime_type: Some(file.mime_type.to_owned()),
        text: text.to_owned(),
        meta: None,
    };
    let (ttl_ms, cache_scope) = cache_hints(current);
    let mut result = ReadResourceResult::new(vec![contents]);
    result.result_type = Some(ResultType::COMPLETE);
    result.ttl_ms = ttl_ms;
    result.cache_scope = cache_scope;
    Ok(result.into())
}

pub(super) fn read_resource_directory(
    uri: &str,
    current: bool,
) -> Result<ReadResourceDirectoryResult, ErrorData> {
    let resources = match uri {
        SKILL_ROOT => {
            let mut refs = Resource::new(REFERENCES_DIR, "references");
            refs.mime_type = Some(DIRECTORY_MIME_TYPE.to_owned());
            vec![FILES[0].to_resource(), refs]
        }
        REFERENCES_DIR => FILES
            .iter()
            .filter(|file| file.uri.starts_with(REFERENCES_PREFIX))
            .map(BundledFile::to_resource)
            .collect(),
        _ => {
            return Err(ErrorData::invalid_params(
                format!("Unknown directory URI: {uri}"),
                None,
            ));
        }
    };
    let (ttl_ms, cache_scope) = cache_hints(current);
    let mut result = ReadResourceDirectoryResult::with_all_items(resources);
    result.result_type = Some(ResultType::COMPLETE);
    result.ttl_ms = ttl_ms;
    result.cache_scope = cache_scope;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::ErrorCode;
    use std::{collections::BTreeSet, path::Path};

    fn collect_relative_paths(root: &Path, dir: &Path, out: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).expect("read skill directory") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                collect_relative_paths(root, &path, out);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .expect("relative path")
                    .to_str()
                    .expect("UTF-8 path")
                    .replace('\\', "/");
                out.insert(format!("{SKILL_ROOT}/{rel}"));
            }
        }
    }

    #[test]
    fn bundled_manifest_matches_skill_directory_and_verifies_bytes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("skills/use-rufa");
        let mut on_disk = BTreeSet::new();
        collect_relative_paths(&root, &root, &mut on_disk);

        let listed = list_skills(true);
        assert_eq!(listed.skills.len(), 1);
        assert_eq!(listed.ttl_ms, Some(CACHE_TTL_MS));
        assert_eq!(listed.cache_scope, Some(CacheScope::Public));
        let skill = &listed.skills[0];
        assert_eq!(skill.uri, SKILL_URI);
        assert_eq!(skill.frontmatter.name, "use-rufa");
        assert!(!skill.frontmatter.description.is_empty());
        skill.validate().expect("valid skill");

        let SkillResources::Files(manifest) = &skill.resources else {
            panic!("expected static file manifest");
        };
        let manifest_uris: BTreeSet<String> = manifest.iter().map(|r| r.uri.clone()).collect();
        assert_eq!(manifest_uris, on_disk);

        for entry in manifest {
            let file = FILES
                .iter()
                .find(|f| f.uri == entry.uri)
                .expect("embedded file");
            entry.verify(file.bytes).expect("digest and size match");
            assert!(read_resource(&entry.uri, true).is_ok());
        }
    }

    #[test]
    fn legacy_sessions_omit_2026_cache_hints() {
        let listed = list_skills(false);
        assert_eq!(listed.ttl_ms, None);
        assert_eq!(listed.cache_scope, None);

        let fetched = get_skill(SKILL_URI, false).expect("get skill");
        assert_eq!(fetched.ttl_ms, None);
        assert_eq!(fetched.cache_scope, None);

        let resources = list_resources(false);
        assert_eq!(resources.ttl_ms, None);
        assert_eq!(resources.cache_scope, None);

        let dir = read_resource_directory(SKILL_ROOT, false).expect("root dir");
        assert_eq!(dir.ttl_ms, None);
        assert_eq!(dir.cache_scope, None);
    }

    #[test]
    fn skill_and_directory_queries_reject_unknown_uris() {
        assert!(get_skill(SKILL_URI, true).is_ok());
        assert_eq!(
            get_skill("skill://unknown/SKILL.md", true)
                .unwrap_err()
                .code,
            ErrorCode::INVALID_PARAMS
        );
        assert_eq!(
            read_resource("skill://use-rufa/missing.md", true)
                .unwrap_err()
                .code,
            ErrorCode::RESOURCE_NOT_FOUND
        );

        let root_dir = read_resource_directory(SKILL_ROOT, true).expect("root dir");
        assert_eq!(root_dir.resources.len(), 2);
        let refs_dir = read_resource_directory(REFERENCES_DIR, true).expect("references dir");
        assert_eq!(refs_dir.resources.len(), FILES.len() - 1);
        assert_eq!(
            read_resource_directory("skill://use-rufa/", true)
                .unwrap_err()
                .code,
            ErrorCode::INVALID_PARAMS
        );
    }
}
