//! `check_workspace_hygiene` — read-only workspace inspection tool.
//!
//! Detects workspace pollution risks before deployment smoke, model handoff,
//! or real development: dirty worktree, untracked temporary/smoke/anchor
//! files, cache directories, secret-like path names, and large untracked
//! files. Never cleans, deletes, restores, or modifies the project. Never
//! reads file contents, env values, tokens, or stdout/stderr bodies.
//! Suspicious secret files are identified by path/name only — contents are
//! never read.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

use super::helpers::{shell_escape_simple, validate_project_relative_path};
use super::shell::ProjectCommandOutput;
use super::tool_result::ToolResult;
use super::ToolRuntime;
use crate::runner_protocol::ShellCommandExecutionState;

const DEFAULT_MAX_FINDINGS: usize = 50;
const MAX_MAX_FINDINGS: usize = 200;
const LARGE_UNTRACKED_BYTES: u64 = 5 * 1024 * 1024; // 5 MiB
const HYGIENE_SCRIPT_TIMEOUT_SECS: u64 = 30;
const HYGIENE_MAX_SCRIPT_ENTRIES: usize = 500;
const HYGIENE_MAX_SIZE_PROBE_COMMAND_LEN: usize = 7_000;

/// Kind of hygiene risk identified for a path or the worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HygieneKind {
    TemporaryFile,
    CachePath,
    SecretLikePath,
    LargeUntrackedFile,
    DirtyWorktree,
}

impl HygieneKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::TemporaryFile => "temporary_file",
            Self::CachePath => "cache_path",
            Self::SecretLikePath => "secret_like_path",
            Self::LargeUntrackedFile => "large_untracked_file",
            Self::DirtyWorktree => "dirty_worktree",
        }
    }
}

/// A single bounded hygiene finding. Never carries file contents, env values,
/// tokens, stdout/stderr bodies, or full diffs.
#[derive(Debug, Clone)]
pub(crate) struct HygieneFinding {
    pub(crate) path: String,
    pub(crate) kind: HygieneKind,
    pub(crate) severity: &'static str,
    pub(crate) tracked_status: String,
    pub(crate) reason: String,
    pub(crate) recommendation: String,
}

// =========================================================================
// Pure classification functions (testable without a runtime)
// =========================================================================

/// True if the path name suggests credentials or environment secrets.
/// Path/name based only — never reads file contents.
pub(crate) fn is_secret_like_path(path: &str) -> bool {
    let normalized = path.to_ascii_lowercase();
    let parts: Vec<&str> = normalized
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.is_empty() {
        return false;
    }
    let last = parts.last().copied().unwrap_or("");

    // `.env` and credential-bearing variants, excluding the small conventional
    // public template allowlist shared with direct project-file policy.
    if !webcodex_core::sensitive_paths::is_public_dotenv_template_component(last)
        && (last == ".env" || last.starts_with(".env."))
    {
        return true;
    }
    // Exact SSH key filenames.
    if matches!(last, "id_rsa" | "id_dsa" | "id_ed25519") {
        return true;
    }
    // Secret-like extensions.
    if last.ends_with(".pem")
        || last.ends_with(".key")
        || last.ends_with(".p12")
        || last.ends_with(".pfx")
    {
        return true;
    }
    // Substring matches in any path component.
    for part in &parts {
        if part.contains("secret")
            || part.contains("token")
            || part.contains("credential")
            || part.contains("passwd")
            || part.contains("password")
        {
            return true;
        }
    }
    false
}

/// Strong path-only evidence suitable for escalating a *tracked* file.
///
/// Source filenames such as `tokens.rs` or `project_credential.rs` document
/// authentication code and are not credential dumps by name alone. Tracked
/// paths therefore require an exact secret filename/directory or a
/// secret-named data/config file. Untracked paths keep the broader
/// `is_secret_like_path` review signal.
pub(crate) fn is_strong_tracked_secret_path(path: &str) -> bool {
    let normalized = path.to_ascii_lowercase();
    let parts: Vec<&str> = normalized
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let Some(last) = parts.last().copied() else {
        return false;
    };
    if (!webcodex_core::sensitive_paths::is_public_dotenv_template_component(last)
        && (last == ".env" || last.starts_with(".env.")))
        || matches!(
            last,
            "id_rsa" | "id_dsa" | "id_ed25519" | "passwd" | ".password"
        )
        || last.ends_with(".pem")
        || last.ends_with(".key")
        || last.ends_with(".p12")
        || last.ends_with(".pfx")
    {
        return true;
    }
    if parts.iter().any(|part| {
        matches!(
            *part,
            "secrets" | "credentials" | "tokens" | ".secrets" | ".credentials" | ".tokens"
        )
    }) {
        return true;
    }
    let Some((stem, extension)) = last.rsplit_once('.') else {
        return false;
    };
    matches!(
        extension,
        "json" | "yaml" | "yml" | "toml" | "ini" | "conf" | "config" | "txt" | "dat"
    ) && matches!(
        stem,
        "token"
            | "tokens"
            | "credential"
            | "credentials"
            | "secret"
            | "secrets"
            | "password"
            | "passwords"
    )
}

/// True if the path matches a known cache/local-state pattern or a top-level
/// generated/dependency directory.
pub(crate) fn is_cache_path(path: &str) -> bool {
    let normalized = path.trim_end_matches('/').to_ascii_lowercase();
    let parts: Vec<&str> = normalized
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.is_empty() {
        return false;
    }
    for part in &parts {
        if matches_cache_component(part) {
            return true;
        }
    }
    // Top-level generated/dependency directories.
    if parts.len() == 1 && matches_top_level_dir(parts[0]) {
        return true;
    }
    false
}

fn matches_cache_component(part: &str) -> bool {
    matches!(
        part,
        "__pycache__"
            | ".pytest_cache"
            | ".mypy_cache"
            | ".ruff_cache"
            | ".cache"
            | "coverage"
            | ".coverage"
            | ".ds_store"
            | "thumbs.db"
    )
}

fn matches_top_level_dir(part: &str) -> bool {
    matches!(
        part,
        "node_modules" | "target" | "vendor" | "dist" | "build" | ".venv" | "venv"
    )
}

/// True if the path name suggests a temporary, smoke, test, or scratch file.
pub(crate) fn is_temporary_file(path: &str) -> bool {
    let normalized = path.to_ascii_lowercase();
    let parts: Vec<&str> = normalized
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.is_empty() {
        return false;
    }
    for part in &parts {
        if part.contains("smoke")
            || part.contains("tmp")
            || part.contains("temp")
            || part.contains("test")
            || part.contains("anchor")
            || part.contains("scratch")
            || part.contains("probe")
            || part.contains("acceptance")
        {
            return true;
        }
    }
    false
}

/// Classify a single path into its highest-priority hygiene risk kind.
///
/// Priority order: secret_like_path > large_untracked_file > cache_path >
/// temporary_file. Only untracked entries are classified for temporary_file
/// and large_untracked_file; the caller decides whether to classify tracked
/// entries at all.
pub(crate) fn classify_hygiene_path(
    path: &str,
    tracked_status: &str,
    size_bytes: Option<u64>,
    large_threshold: u64,
) -> Option<HygieneKind> {
    // Secret-like paths take priority (highest severity).
    if is_secret_like_path(path) {
        return Some(HygieneKind::SecretLikePath);
    }
    // Large untracked files (size metadata only, never read contents).
    if tracked_status == "untracked" {
        if let Some(size) = size_bytes {
            if size > large_threshold {
                return Some(HygieneKind::LargeUntrackedFile);
            }
        }
    }
    // Cache paths.
    if is_cache_path(path) {
        return Some(HygieneKind::CachePath);
    }
    // Temporary files (untracked only — tracked test files are expected).
    if tracked_status == "untracked" && is_temporary_file(path) {
        return Some(HygieneKind::TemporaryFile);
    }
    None
}

/// Severity for a hygiene kind and tracked status.
pub(crate) fn severity_for_hygiene_kind(kind: HygieneKind, tracked_status: &str) -> &'static str {
    match kind {
        HygieneKind::SecretLikePath => {
            if tracked_status == "tracked" {
                "critical"
            } else {
                "high"
            }
        }
        HygieneKind::LargeUntrackedFile => "medium",
        HygieneKind::DirtyWorktree => "medium",
        HygieneKind::CachePath => "low",
        HygieneKind::TemporaryFile => "low",
    }
}

/// Bound findings to `max_findings`, returning the truncated list and whether
/// truncation occurred.
pub(crate) fn bound_hygiene_findings(
    mut findings: Vec<HygieneFinding>,
    max_findings: usize,
) -> (Vec<HygieneFinding>, bool) {
    if findings.len() <= max_findings {
        return (findings, false);
    }
    findings.truncate(max_findings);
    (findings, true)
}

/// Human-readable reason for a hygiene finding.
fn hygiene_reason(kind: HygieneKind, path: &str) -> String {
    match kind {
        HygieneKind::TemporaryFile => "untracked smoke/temporary file".to_string(),
        HygieneKind::CachePath => {
            if matches_top_level_dir(&path.trim_end_matches('/').to_ascii_lowercase()) {
                "large/generated dependency directory".to_string()
            } else {
                "untracked cache or local state path".to_string()
            }
        }
        HygieneKind::SecretLikePath => {
            "path name suggests credentials or environment secrets".to_string()
        }
        HygieneKind::LargeUntrackedFile => {
            format!("untracked file exceeds {} bytes", LARGE_UNTRACKED_BYTES)
        }
        HygieneKind::DirtyWorktree => {
            "git worktree has tracked modifications, staged changes, deletions, or renames"
                .to_string()
        }
    }
}

/// Recommendation for a hygiene finding.
fn hygiene_recommendation(kind: HygieneKind) -> String {
    match kind {
        HygieneKind::TemporaryFile => {
            "review and remove if it was only used for a smoke test".to_string()
        }
        HygieneKind::CachePath => "add to .gitignore or remove if not needed".to_string(),
        HygieneKind::SecretLikePath => {
            "do not print contents; verify it is ignored or remove it from the workspace"
                .to_string()
        }
        HygieneKind::LargeUntrackedFile => {
            "review whether this file should be tracked or ignored".to_string()
        }
        HygieneKind::DirtyWorktree => {
            "review changes with read_workspace_changes or git_diff before proceeding".to_string()
        }
    }
}

/// Build bounded actionable guidance from actual findings. A clean workspace
/// intentionally has no suggested action; the pass verdict already carries
/// the authoritative clean state without repeating prose.
fn suggested_hygiene_actions(findings: &[HygieneFinding]) -> Vec<Value> {
    let mut actions: Vec<Value> = Vec::new();
    if !findings.is_empty() {
        actions.push(Value::String(
            "review findings before continuing".to_string(),
        ));
    }
    if findings
        .iter()
        .any(|f| f.kind == HygieneKind::SecretLikePath)
    {
        actions.push(Value::String(
            "do not print or read secret-like file contents; verify they are gitignored or remove them".to_string(),
        ));
    }
    if findings
        .iter()
        .any(|f| f.kind == HygieneKind::TemporaryFile)
    {
        actions.push(Value::String(
            "use discard_untracked only for files you intentionally created".to_string(),
        ));
    }
    actions
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Coverage {
    NonGit,
    Complete,
    Incomplete,
}

fn build_hygiene_summary(
    project: &str,
    resolved_project: Option<&str>,
    coverage: Coverage,
    findings: &[HygieneFinding],
    truncated: bool,
) -> Value {
    let mut critical = 0u64;
    let mut high = 0u64;
    let mut medium = 0u64;
    let mut low = 0u64;
    let mut untracked_count = 0u64;
    let mut tracked_count = 0u64;
    let mut large_files = 0u64;
    let mut secret_like = 0u64;
    let mut cache_paths = 0u64;

    for finding in findings {
        match finding.severity {
            "critical" => critical += 1,
            "high" => high += 1,
            "medium" => medium += 1,
            "low" => low += 1,
            _ => {}
        }
        if finding.tracked_status == "untracked" {
            untracked_count += 1;
        } else {
            tracked_count += 1;
        }
        match finding.kind {
            HygieneKind::LargeUntrackedFile => large_files += 1,
            HygieneKind::SecretLikePath => secret_like += 1,
            HygieneKind::CachePath => cache_paths += 1,
            _ => {}
        }
    }

    let clean = match coverage {
        Coverage::NonGit => None,
        Coverage::Incomplete if findings.is_empty() => None,
        _ => Some(findings.is_empty()),
    };

    let findings_json: Vec<Value> = findings
        .iter()
        .map(|f| {
            json!({
                "path": f.path,
                "kind": f.kind.as_str(),
                "severity": f.severity,
                "tracked_status": f.tracked_status,
                "reason": f.reason,
                "recommendation": f.recommendation,
            })
        })
        .collect();

    let suggested_next_actions = suggested_hygiene_actions(findings);
    let verdict = hygiene_verdict(coverage, findings, truncated, &suggested_next_actions);
    let counts = [
        ("findings", findings.len() as u64),
        ("critical", critical),
        ("high", high),
        ("medium", medium),
        ("low", low),
        ("untracked", untracked_count),
        ("tracked", tracked_count),
        ("large_files", large_files),
        ("secret_like_paths", secret_like),
        ("cache_paths", cache_paths),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .map(|(name, count)| (name.to_string(), Value::from(count)))
    .collect::<serde_json::Map<_, _>>();

    // Successful hygiene output is sparse by default: omitted evidence means
    // zero/empty/false. Positive findings, warnings, and truncation always stay
    // explicit so payload reduction cannot hide actionable risk.
    let mut summary = json!({
        "project": project,
        "resolved_project": resolved_project,
        "git_available": coverage != Coverage::NonGit,
        "clean": clean,
        "verdict": verdict,
    });
    if !counts.is_empty() {
        summary["counts"] = Value::Object(counts);
    }
    if !findings_json.is_empty() {
        summary["findings"] = Value::Array(findings_json);
    }
    if truncated || coverage == Coverage::Incomplete {
        summary["truncated"] = Value::Bool(true);
    }
    if coverage == Coverage::NonGit {
        summary["warnings"] = json!(["non_git_project"]);
    }
    summary
}

fn hygiene_verdict(
    coverage: Coverage,
    findings: &[HygieneFinding],
    truncated: bool,
    suggested_next_actions: &[Value],
) -> Value {
    let mut blocking_reasons: Vec<&'static str> = Vec::new();
    let mut warning_reasons: Vec<&'static str> = Vec::new();
    let mut actions = suggested_next_actions
        .iter()
        .filter_map(Value::as_str)
        .map(ToString::to_string)
        .collect::<Vec<_>>();

    if coverage == Coverage::Incomplete {
        push_unique_reason(&mut warning_reasons, "inspection_incomplete");
        push_unique_action(
            &mut actions,
            "review remaining Git status and tracked paths before closeout",
        );
    }
    if coverage == Coverage::NonGit {
        push_unique_reason(&mut warning_reasons, "git_unavailable");
        push_unique_action(
            &mut actions,
            "git-backed hygiene checks unavailable; continue with non-git review evidence",
        );
    }

    if !findings.is_empty() {
        if findings
            .iter()
            .any(|finding| finding.kind == HygieneKind::SecretLikePath)
        {
            push_unique_reason(&mut blocking_reasons, "sensitive_path_risk");
            push_unique_action(&mut actions, "review secret-like paths before closeout");
        } else {
            push_unique_reason(&mut warning_reasons, "hygiene_findings_present");
        }
    }

    if truncated {
        push_unique_reason(&mut warning_reasons, "truncated_by_limit");
        push_unique_action(
            &mut actions,
            "rerun check_workspace_hygiene with a higher max_findings if needed",
        );
    }

    let status = if blocking_reasons.is_empty() {
        if warning_reasons.is_empty() {
            "pass"
        } else {
            "warn"
        }
    } else {
        "fail"
    };

    json!({
        "status": status,
        "blocking": !blocking_reasons.is_empty(),
        "blocking_reasons": blocking_reasons,
        "warning_reasons": warning_reasons,
        "suggested_next_actions": actions,
    })
}

fn push_unique_reason(reasons: &mut Vec<&'static str>, reason: &'static str) {
    if !reasons.iter().any(|existing| existing == &reason) {
        reasons.push(reason);
    }
}

fn push_unique_action(actions: &mut Vec<String>, action: &str) {
    if !actions.iter().any(|existing| existing == action) {
        actions.push(action.to_string());
    }
}

// =========================================================================
// Fixed read-only diagnostic commands
// =========================================================================

// Keep status and inventory on separate bounded captures. File names cannot
// displace or impersonate the Runner's structured exit status.
pub(crate) const HYGIENE_STATUS: &str = "LC_ALL=C git status --porcelain=v1";
const HYGIENE_TRACKED: &str = "git ls-files";

fn completed(output: &ProjectCommandOutput) -> bool {
    output.execution_state == ShellCommandExecutionState::Completed && output.error.is_none()
}

fn decode_hygiene_porcelain_path(path: &str) -> String {
    let path = path.trim();
    if path.len() >= 2 && path.starts_with('"') && path.ends_with('"') {
        path[1..path.len() - 1]
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
    } else {
        path.to_string()
    }
}

fn hygiene_path_is_metadata_safe(path: &str) -> bool {
    let trimmed = path.trim();
    !trimmed.is_empty()
        && trimmed != "."
        && validate_project_relative_path(trimmed).is_ok()
        && !trimmed.split('/').any(|part| part.is_empty())
}

// Runner retains a tail, whose first line may begin inside a filename.
fn captured_lines(output: &ProjectCommandOutput) -> impl Iterator<Item = &str> {
    output
        .stdout
        .lines()
        .skip(usize::from(output.stdout_truncated))
}

struct HygieneEntry {
    path: String,
    tracked: bool,
    changed: bool,
}

fn parse_hygiene_entries(
    status: &ProjectCommandOutput,
    inventory: Option<&ProjectCommandOutput>,
) -> (Vec<HygieneEntry>, Coverage) {
    let mut incomplete = status.stdout_truncated;
    let mut entries = Vec::new();
    let mut seen_paths = HashSet::new();
    for line in captured_lines(status) {
        if entries.len() == HYGIENE_MAX_SCRIPT_ENTRIES {
            incomplete = true;
            break;
        }
        let [x, y, b' ', _, ..] = line.as_bytes() else {
            incomplete = true;
            continue;
        };
        let path_part = &line[3..];
        let path = decode_hygiene_porcelain_path(
            path_part
                .split_once(" -> ")
                .map_or(path_part, |(_, dst)| dst),
        );
        if path.is_empty() {
            incomplete = true;
            continue;
        }
        seen_paths.insert(path.clone());
        entries.push(HygieneEntry {
            path,
            tracked: (*x, *y) != (b'?', b'?'),
            changed: true,
        });
    }
    if let Some(output) = inventory {
        incomplete |= output.stdout_truncated;
        for line in captured_lines(output) {
            let path = decode_hygiene_porcelain_path(line);
            if path.is_empty() || !seen_paths.insert(path.clone()) {
                continue;
            }
            if entries.len() == HYGIENE_MAX_SCRIPT_ENTRIES {
                incomplete = true;
                break;
            }
            entries.push(HygieneEntry {
                path,
                tracked: true,
                changed: false,
            });
        }
    }
    (
        entries,
        if incomplete {
            Coverage::Incomplete
        } else {
            Coverage::Complete
        },
    )
}

fn hygiene_size_probe_command(paths: &[String]) -> String {
    let mut command = String::new();
    for path in paths {
        command.push_str("p=");
        command.push_str(&shell_escape_simple(path));
        command.push_str(
            "; if [ -f \"$p\" ] && [ ! -L \"$p\" ]; then \
                 bytes=$(wc -c < \"$p\" 2>/dev/null | tr -d '[:space:]'); \
                 case \"$bytes\" in ''|*[!0-9]*) ;; *) printf '%s\\t%s\\n' \"$bytes\" \"$p\" ;; esac; \
               fi\n",
        );
    }
    command
}

fn parse_hygiene_size_probe_stdout(output: &ProjectCommandOutput) -> HashMap<String, u64> {
    let mut sizes = HashMap::new();
    for line in captured_lines(output) {
        let Some((size, path)) = line.split_once('\t') else {
            continue;
        };
        let Ok(size) = size.parse::<u64>() else {
            continue;
        };
        if hygiene_path_is_metadata_safe(path) {
            sizes.insert(path.to_string(), size);
        }
    }
    sizes
}

fn hygiene_size_probe_batches(entries: &[HygieneEntry]) -> Vec<Vec<String>> {
    let mut batches: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut current_len = 0usize;
    for entry in entries {
        if entry.tracked {
            continue;
        }
        let path = entry.path.as_str();
        if !hygiene_path_is_metadata_safe(path) {
            continue;
        }
        let escaped_len = shell_escape_simple(path).len().saturating_add(180);
        if !current.is_empty()
            && current_len.saturating_add(escaped_len) > HYGIENE_MAX_SIZE_PROBE_COMMAND_LEN
        {
            batches.push(std::mem::take(&mut current));
            current_len = 0;
        }
        current.push(path.to_string());
        current_len = current_len.saturating_add(escaped_len);
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

// =========================================================================
// Runtime method
// =========================================================================

impl ToolRuntime {
    pub(crate) async fn workspace_hygiene_check(
        &self,
        project: String,
        max_findings: Option<usize>,
        include_tracked: Option<bool>,
        session_id: Option<String>,
    ) -> ToolResult {
        let _ = session_id; // Recorded by the dispatch layer.

        let max_findings = max_findings
            .filter(|n| *n > 0)
            .unwrap_or(DEFAULT_MAX_FINDINGS)
            .clamp(1, MAX_MAX_FINDINGS);
        let include_tracked = include_tracked.unwrap_or(false);

        // Resolve the project to get the canonical resolved id for the output.
        let resolved = match self.resolve_project_input(&project).await {
            Ok(resolved) => resolved,
            Err(err) => return err.into_tool_result(),
        };
        let resolved_project = resolved.resolved_id.clone();

        let capture = |script| {
            self.run_resolved_project_command_capture(
                &resolved.config,
                script,
                HYGIENE_SCRIPT_TIMEOUT_SECS,
                None,
                true,
            )
        };
        let status = match capture(HYGIENE_STATUS.to_owned()).await {
            Ok(output) if completed(&output) && output.exit_code == Some(0) => output,
            Ok(output)
                if completed(&output)
                    && output.exit_code == Some(128)
                    && !output.stderr_truncated
                    && output.stderr.contains("not a git repository") =>
            {
                return ToolResult::ok(build_hygiene_summary(
                    &project,
                    Some(&resolved_project),
                    Coverage::NonGit,
                    &[],
                    false,
                ));
            }
            Ok(_) => return ToolResult::err("Git status could not be verified"),
            Err(e) => return ToolResult::err(e),
        };
        let inventory = if include_tracked {
            capture(HYGIENE_TRACKED.to_owned())
                .await
                .ok()
                .filter(|output| completed(output) && output.exit_code == Some(0))
        } else {
            None
        };
        let (entries, mut coverage) = parse_hygiene_entries(&status, inventory.as_ref());
        if include_tracked && inventory.is_none() {
            coverage = Coverage::Incomplete;
        }
        let mut size_bytes_by_path = HashMap::new();
        for batch in hygiene_size_probe_batches(&entries) {
            match capture(hygiene_size_probe_command(&batch)).await {
                Ok(output) if completed(&output) && output.exit_code == Some(0) => {
                    if output.stdout_truncated {
                        coverage = Coverage::Incomplete;
                    }
                    size_bytes_by_path.extend(parse_hygiene_size_probe_stdout(&output));
                }
                _ => coverage = Coverage::Incomplete,
            }
        }

        // Build findings from the entries.
        let mut findings: Vec<HygieneFinding> = Vec::new();
        for entry in &entries {
            let path = entry.path.as_str();
            let (kind, tracked_status) = if entry.tracked {
                if !include_tracked || !is_strong_tracked_secret_path(path) {
                    continue;
                }
                (HygieneKind::SecretLikePath, "tracked")
            } else {
                let Some(kind) = classify_hygiene_path(
                    path,
                    "untracked",
                    size_bytes_by_path.get(path).copied(),
                    LARGE_UNTRACKED_BYTES,
                ) else {
                    continue;
                };
                (kind, "untracked")
            };
            findings.push(HygieneFinding {
                path: path.to_string(),
                kind,
                severity: severity_for_hygiene_kind(kind, tracked_status),
                tracked_status: tracked_status.to_string(),
                reason: hygiene_reason(kind, path),
                recommendation: hygiene_recommendation(kind),
            });
        }

        // Ordinary untracked files also prove a dirty worktree, even if none
        // of their names or sizes warrant an individual hygiene finding.
        let tracked_changes = entries.iter().any(|entry| entry.tracked && entry.changed);
        if tracked_changes || (findings.is_empty() && entries.iter().any(|entry| !entry.tracked)) {
            let kind = HygieneKind::DirtyWorktree;
            let tracked_status = if tracked_changes {
                "tracked"
            } else {
                "untracked"
            };
            findings.push(HygieneFinding {
                path: "(worktree)".to_string(),
                kind,
                severity: severity_for_hygiene_kind(kind, tracked_status),
                tracked_status: tracked_status.to_string(),
                reason: if tracked_changes {
                    hygiene_reason(kind, "")
                } else {
                    "git worktree has untracked files".into()
                },
                recommendation: hygiene_recommendation(kind),
            });
        }

        // Bound the findings.
        let (findings, truncated) = bound_hygiene_findings(findings, max_findings);

        let summary = build_hygiene_summary(
            &project,
            Some(&resolved_project),
            coverage,
            &findings,
            truncated,
        );

        ToolResult::ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_like_path_detection() {
        assert!(is_secret_like_path(".env"));
        assert!(is_secret_like_path(".env.local"));
        assert!(is_secret_like_path(".env.production"));
        assert!(!is_secret_like_path(".env.example"));
        assert!(!is_secret_like_path(".ENV.SAMPLE"));
        assert!(is_secret_like_path(".env.example.local"));
        assert!(is_secret_like_path("secrets/.env.example"));
        assert!(is_secret_like_path("secrets/api.key"));
        assert!(is_secret_like_path("config/token.json"));
        assert!(is_secret_like_path("id_rsa"));
        assert!(is_secret_like_path("id_ed25519"));
        assert!(is_secret_like_path("cert.pem"));
        assert!(is_secret_like_path("private.key"));
        assert!(is_secret_like_path("cert.p12"));
        assert!(is_secret_like_path("cert.pfx"));
        assert!(is_secret_like_path("config/credentials.yaml"));
        assert!(is_secret_like_path("passwd"));
        assert!(is_secret_like_path(".password"));

        assert!(!is_secret_like_path("src/main.rs"));
        assert!(!is_secret_like_path("README.md"));
        assert!(!is_secret_like_path("environment.rs"));
    }

    #[test]
    fn tracked_secret_path_requires_strong_path_evidence() {
        for path in [
            ".env",
            ".env.production",
            "id_ed25519",
            "config/token.json",
            "credentials/service.yaml",
            "private.pem",
            "secrets/.env.example",
        ] {
            assert!(
                is_strong_tracked_secret_path(path),
                "expected strong secret path: {path}"
            );
        }
        for path in [
            "src/auth/tokens.rs",
            "src/auth/project_credential.rs",
            "src/runner_tokens_http.rs",
            "docs/token-design.md",
            "tests/credential_parser.ts",
            ".env.example",
            ".ENV.DIST",
        ] {
            assert!(
                !is_strong_tracked_secret_path(path),
                "ordinary source/doc path must not be critical: {path}"
            );
        }
    }

    #[test]
    fn cache_path_detection() {
        assert!(is_cache_path("__pycache__/"));
        assert!(is_cache_path(".pytest_cache/"));
        assert!(is_cache_path(".mypy_cache/"));
        assert!(is_cache_path(".ruff_cache/"));
        assert!(is_cache_path("src/.cache"));
        assert!(is_cache_path(".coverage"));
        assert!(is_cache_path("coverage/"));
        assert!(is_cache_path(".DS_Store"));
        assert!(is_cache_path("Thumbs.db"));
        assert!(is_cache_path("node_modules/"));
        assert!(is_cache_path("target/"));
        assert!(is_cache_path("vendor/"));
        assert!(is_cache_path("dist/"));
        assert!(is_cache_path("build/"));
        assert!(is_cache_path(".venv/"));
        assert!(is_cache_path("venv/"));

        assert!(!is_cache_path("src/main.rs"));
        assert!(!is_cache_path("README.md"));
    }

    #[test]
    fn temporary_file_detection() {
        assert!(is_temporary_file(".webcodex-smoke-acceptance.txt"));
        assert!(is_temporary_file("tmp/foo.txt"));
        assert!(is_temporary_file("scratch.txt"));
        assert!(is_temporary_file("test_probe.py"));
        assert!(is_temporary_file("anchor.txt"));
        assert!(is_temporary_file("acceptance_result.json"));

        assert!(!is_temporary_file("src/main.rs"));
        assert!(!is_temporary_file("README.md"));
    }

    #[test]
    fn classify_prioritizes_secret_over_large() {
        let kind = classify_hygiene_path(
            ".env.local",
            "untracked",
            Some(10 * 1024 * 1024),
            LARGE_UNTRACKED_BYTES,
        );
        assert_eq!(kind, Some(HygieneKind::SecretLikePath));
    }

    #[test]
    fn classify_large_untracked_file() {
        let kind = classify_hygiene_path(
            "big.bin",
            "untracked",
            Some(6 * 1024 * 1024),
            LARGE_UNTRACKED_BYTES,
        );
        assert_eq!(kind, Some(HygieneKind::LargeUntrackedFile));
    }

    #[test]
    fn classify_temporary_file_untracked_only() {
        let kind = classify_hygiene_path("scratch.txt", "untracked", None, LARGE_UNTRACKED_BYTES);
        assert_eq!(kind, Some(HygieneKind::TemporaryFile));

        // Tracked temporary files are not classified (tracked test files are expected).
        let kind = classify_hygiene_path("scratch.txt", "tracked", None, LARGE_UNTRACKED_BYTES);
        assert_eq!(kind, None);
    }

    #[test]
    fn classify_cache_path() {
        let kind =
            classify_hygiene_path(".pytest_cache/", "untracked", None, LARGE_UNTRACKED_BYTES);
        assert_eq!(kind, Some(HygieneKind::CachePath));
    }

    #[test]
    fn severity_for_secret_like_path() {
        assert_eq!(
            severity_for_hygiene_kind(HygieneKind::SecretLikePath, "untracked"),
            "high"
        );
        assert_eq!(
            severity_for_hygiene_kind(HygieneKind::SecretLikePath, "tracked"),
            "critical"
        );
    }

    #[test]
    fn bound_findings_truncates() {
        let findings: Vec<HygieneFinding> = (0..60)
            .map(|i| HygieneFinding {
                path: format!("tmp/file_{i}.txt"),
                kind: HygieneKind::TemporaryFile,
                severity: "low",
                tracked_status: "untracked".to_string(),
                reason: "test".to_string(),
                recommendation: "test".to_string(),
            })
            .collect();
        let (bounded, truncated) = bound_hygiene_findings(findings, 10);
        assert_eq!(bounded.len(), 10);
        assert!(truncated);
    }

    #[test]
    fn bound_findings_no_truncation() {
        let findings = vec![HygieneFinding {
            path: "tmp/file.txt".to_string(),
            kind: HygieneKind::TemporaryFile,
            severity: "low",
            tracked_status: "untracked".to_string(),
            reason: "test".to_string(),
            recommendation: "test".to_string(),
        }];
        let (bounded, truncated) = bound_hygiene_findings(findings, 50);
        assert_eq!(bounded.len(), 1);
        assert!(!truncated);
    }

    #[test]
    fn build_summary_clean_git_repo() {
        let summary = build_hygiene_summary(
            "agent:oe:demo",
            Some("agent:oe:demo"),
            Coverage::Complete,
            &[],
            false,
        );
        assert_eq!(summary["git_available"], true);
        assert_eq!(summary["clean"], true);
        for omitted in [
            "counts",
            "findings",
            "truncated",
            "warnings",
            "suggested_next_actions",
        ] {
            assert!(
                summary.get(omitted).is_none(),
                "clean hygiene summary must omit default field {omitted}: {summary}"
            );
        }
        assert_eq!(summary["verdict"]["status"], "pass");
        assert_eq!(summary["verdict"]["blocking"], false);
        assert!(summary["verdict"]["suggested_next_actions"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn build_summary_non_git_project() {
        let summary = build_hygiene_summary(
            "agent:oe:demo",
            Some("agent:oe:demo"),
            Coverage::NonGit,
            &[],
            false,
        );
        assert_eq!(summary["git_available"], false);
        assert!(summary["clean"].is_null());
        assert!(!summary["warnings"].as_array().unwrap().is_empty());
        for omitted in ["counts", "findings", "truncated", "suggested_next_actions"] {
            assert!(
                summary.get(omitted).is_none(),
                "non-git summary must omit empty/default field {omitted}: {summary}"
            );
        }
    }

    #[test]
    fn build_summary_with_findings() {
        let findings = vec![
            HygieneFinding {
                path: ".env.local".to_string(),
                kind: HygieneKind::SecretLikePath,
                severity: "high",
                tracked_status: "untracked".to_string(),
                reason: "test".to_string(),
                recommendation: "test".to_string(),
            },
            HygieneFinding {
                path: "scratch.txt".to_string(),
                kind: HygieneKind::TemporaryFile,
                severity: "low",
                tracked_status: "untracked".to_string(),
                reason: "test".to_string(),
                recommendation: "test".to_string(),
            },
        ];
        let summary = build_hygiene_summary(
            "agent:oe:demo",
            Some("agent:oe:demo"),
            Coverage::Complete,
            &findings,
            false,
        );
        assert_eq!(summary["clean"], false);
        assert_eq!(summary["counts"]["findings"], 2);
        assert_eq!(summary["counts"]["high"], 1);
        assert_eq!(summary["counts"]["low"], 1);
        assert_eq!(summary["counts"]["secret_like_paths"], 1);
        assert_eq!(summary["counts"]["untracked"], 2);
        assert_eq!(summary["findings"].as_array().unwrap().len(), 2);
        for zero_count in [
            "critical",
            "medium",
            "tracked",
            "large_files",
            "cache_paths",
        ] {
            assert!(
                summary["counts"].get(zero_count).is_none(),
                "zero count {zero_count} must be omitted: {summary}"
            );
        }
        assert!(summary.get("truncated").is_none());
        assert!(summary.get("warnings").is_none());
        assert!(summary.get("suggested_next_actions").is_none());
    }
}
