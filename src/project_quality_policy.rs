//! Optional, immutable Server-owned requirements for managed coding closeout.
//! No request, worktree file, or Runner capability can modify this configuration.
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::Read;
use webcodex_core::project_validation::ProjectValidationAdapter;
use webcodex_core::runner_protocol::PROJECT_ROOT_FINGERPRINT_PREFIX;

const CONFIG_ENV: &str = "WEBCODEX_PROJECT_QUALITY_POLICY_FILE";
const MAX_CONFIG_BYTES: usize = 64 * 1024;
const MAX_PROJECTS: usize = 128;

#[derive(Debug, Clone, Default)]
pub(crate) struct ProjectQualityPolicies(BTreeMap<String, ProjectQualityPolicy>);

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectQualityPolicy {
    project: String,
    pub(crate) expected_root_fingerprint: String,
    pub(crate) adapter: ProjectValidationAdapter,
    pub(crate) required: RequiredValidation,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RequiredValidation {
    #[serde(default)]
    pub(crate) check: bool,
    pub(crate) test: Option<RequiredTest>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RequiredTest {
    pub(crate) min_tests: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyFile {
    projects: Vec<ProjectQualityPolicy>,
}

impl ProjectQualityPolicies {
    pub(crate) fn from_env() -> Result<Self, String> {
        let Some(path) = std::env::var_os(CONFIG_ENV) else {
            return Ok(Self::default());
        };
        let path = std::path::PathBuf::from(path);
        if !path.is_absolute() {
            return Err(format!(
                "{CONFIG_ENV} must be an absolute operator-controlled file path"
            ));
        }
        if !std::fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
            return Err(format!("{CONFIG_ENV}: policy must be a regular file"));
        }
        let file = std::fs::File::open(path)
            .map_err(|_| format!("{CONFIG_ENV}: cannot open policy file"))?;
        if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Err(format!("{CONFIG_ENV}: policy must be a regular file"));
        }
        let mut bytes = Vec::new();
        file.take((MAX_CONFIG_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| format!("{CONFIG_ENV}: cannot read policy file"))?;
        Self::from_json(&bytes)
    }

    pub(crate) fn from_json(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_CONFIG_BYTES {
            return Err(format!("{CONFIG_ENV}: policy file exceeds size limit"));
        }
        let file: PolicyFile = serde_json::from_slice(bytes)
            .map_err(|_| format!("{CONFIG_ENV}: invalid policy JSON"))?;
        if file.projects.len() > MAX_PROJECTS {
            return Err(format!("{CONFIG_ENV}: too many project policies"));
        }
        let mut policies = BTreeMap::new();
        for policy in file.projects {
            let valid_id = policy
                .project
                .strip_prefix("agent:")
                .and_then(|id| id.split_once(':'))
                .is_some_and(|(runner, project)| {
                    !runner.is_empty()
                        && runner.len() <= 128
                        && !runner.chars().any(|c| c.is_control() || c.is_whitespace())
                        && !project.is_empty()
                        && !matches!(project, "." | "..")
                        && project.len() <= 200
                        && project
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                });
            let valid_root = policy
                .expected_root_fingerprint
                .strip_prefix(PROJECT_ROOT_FINGERPRINT_PREFIX)
                .is_some_and(|digest| {
                    digest.len() == 64
                        && digest
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                });
            if !valid_id
                || !valid_root
                || policy.adapter == ProjectValidationAdapter::Auto
                || (!policy.required.check && policy.required.test.is_none())
                || policy
                    .required
                    .test
                    .as_ref()
                    .is_some_and(|test| !(1..=1_000_000).contains(&test.min_tests))
            {
                return Err(format!(
                    "{CONFIG_ENV}: invalid project validation requirement"
                ));
            }
            if policies.insert(policy.project.clone(), policy).is_some() {
                return Err(format!("{CONFIG_ENV}: duplicate project policy"));
            }
        }
        Ok(Self(policies))
    }

    pub(crate) fn get(&self, project: &str) -> Option<&ProjectQualityPolicy> {
        self.0.get(project)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry() -> serde_json::Value {
        json!({
            "project": "agent:runner:demo",
            "expected_root_fingerprint": format!("{PROJECT_ROOT_FINGERPRINT_PREFIX}{}", "a".repeat(64)),
            "adapter": "rust",
            "required": {"check": true, "test": {"min_tests": 2}}
        })
    }

    fn parse(entries: Vec<serde_json::Value>) -> Result<ProjectQualityPolicies, String> {
        ProjectQualityPolicies::from_json(
            &serde_json::to_vec(&json!({"projects": entries})).unwrap(),
        )
    }

    #[test]
    fn quality_policy_is_opt_in_and_bound_to_canonical_project() {
        assert!(ProjectQualityPolicies::default()
            .get("agent:runner:demo")
            .is_none());
        let policies = parse(vec![entry()]).unwrap();
        let policy = policies.get("agent:runner:demo").unwrap();
        assert_eq!(policy.adapter, ProjectValidationAdapter::Rust);
        assert!(policy.required.check);
        assert_eq!(policy.required.test.as_ref().unwrap().min_tests, 2);
        assert!(policies.get("demo").is_none());
        assert!(policies.get("agent:other:demo").is_none());
        let mut dotted = entry();
        dotted["project"] = json!("agent:runner:demo.v1");
        assert!(parse(vec![dotted])
            .unwrap()
            .get("agent:runner:demo.v1")
            .is_some());
    }

    #[test]
    fn quality_policy_rejects_invalid_and_duplicate_configurations() {
        assert!(parse(vec![entry(), entry()]).is_err());
        assert!(parse(vec![entry(); MAX_PROJECTS + 1]).is_err());
        assert!(ProjectQualityPolicies::from_json(&vec![b' '; MAX_CONFIG_BYTES + 1]).is_err());
        for (field, invalid) in [
            ("project", json!("demo")),
            ("project", json!("agent:runner:.")),
            ("project", json!("agent:runner:..")),
            ("expected_root_fingerprint", json!("invalid")),
            ("adapter", json!("auto")),
            ("required", json!({})),
            ("required", json!({"test": {"min_tests": 0}})),
            ("required", json!({"test": {"min_tests": 1000001}})),
            (
                "required",
                json!({"test": {"min_tests": 1, "filter": "one"}}),
            ),
            ("unexpected", json!(true)),
        ] {
            let mut item = entry();
            item[field] = invalid;
            assert!(parse(vec![item]).is_err(), "{field}");
        }
    }
}
