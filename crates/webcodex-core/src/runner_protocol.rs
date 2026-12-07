use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Published v0.5.1 Workflow Session binding to one registration and root.
pub fn workflow_project_identity(
    root_fingerprint: Option<&str>,
    registered_path: &str,
    registration_incarnation: Option<&str>,
) -> Option<String> {
    use sha2::{Digest, Sha256};
    let incarnation = registration_incarnation.filter(|value| !value.is_empty())?;
    let (kind, root) = match root_fingerprint.filter(|fp| !fp.trim().is_empty()) {
        Some(root) => ("canonical-root", root),
        None => ("registered-path", registered_path),
    };
    let mut digest = Sha256::new();
    digest.update(b"webcodex.workflow-project-registration.v2\0");
    for component in [kind, incarnation] {
        digest.update(component.as_bytes());
        digest.update(b"\0");
    }
    digest.update(root.as_bytes());
    Some(format!("{:x}", digest.finalize()))
}

/// Shared registration/configuration bounds for optional Runner metadata.
const MAX_RUNNER_FIELD_LEN: usize = 200;
pub fn validate_optional_runner_field(value: &Option<String>, field: &str) -> Result<(), String> {
    if let Some(value) = value {
        if value.chars().count() > MAX_RUNNER_FIELD_LEN {
            return Err(format!(
                "{} is too long; maximum is {} characters",
                field, MAX_RUNNER_FIELD_LEN
            ));
        }
        if value.contains('\0') {
            return Err(format!("{} cannot contain NUL bytes", field));
        }
    }
    Ok(())
}

mod job;
mod transport;

#[cfg(test)]
mod tests;

pub use job::{
    normalize_cargo_excluded_packages, normalize_cargo_packages, normalize_cargo_value,
    normalize_go_packages, normalize_go_test_filter, normalize_go_test_packages,
    normalize_pytest_filter, normalize_rust_test_filter, valid_rust_test_filter, RunnerJobResult,
    RunnerJobUpdateRequest, RunnerJobUpdateResponse, RunnerShellJobResult, ShellJobActivity,
    ShellJobActivityPhase, ShellJobActivitySource, ShellJobActivityState, ShellJobCodexMetadata,
    ShellJobContext, ShellJobInfo, ShellJobInventory, ShellJobLogSnapshot, ShellJobSnapshot,
    ShellJobStreamSnapshot, ShellJobStructuredExecutionMetadata, ShellJobTestCountEvidence,
    ShellJobValidationMetadata, ShellJobValidationProgress, ShellJobValidationStep,
    CARGO_PACKAGE_MAX_ITEMS, CARGO_TEST_MIN_TESTS_MAX, CARGO_VALUE_MAX_BYTES,
    GO_TEST_PACKAGE_MAX_BYTES, GO_TEST_PACKAGE_MAX_ITEMS, JOB_INVENTORY_MAX_ACTIVE_JOBS,
    JOB_INVENTORY_MAX_JOBS, JOB_INVENTORY_MAX_SERIALIZED_BYTES, JOB_INVENTORY_MAX_TERMINAL_JOBS,
    JOB_SNAPSHOT_STREAM_MAX_BYTES, JOB_TERMINAL_RETENTION_SECS, RUNNER_JOB_CONCURRENCY_MAX,
    RUNNER_JOB_CONCURRENCY_MIN, RUST_TEST_FILTER_MAX_BYTES, VALIDATION_ASSERTION_NAME_MAX_CHARS,
};

pub use transport::{
    encode_quic_frame, encode_quic_register_frame, read_quic_frame, read_quic_register_frame,
    write_quic_frame, write_quic_register_frame, QuicFrameError, QuicRegisterFrame, RunnerEnvelope,
    QUIC_FRAME_MAX_BYTES, RUNNER_ENVELOPE_MAX_BYTES,
};

pub const EXTERNAL_SEARCH_REQUEST_PREFIX: &str = "# webcodex:search_project_text:v1";

fn default_shell_true() -> bool {
    true
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_timeout_secs() -> u64 {
    120
}

fn default_wait_timeout_secs() -> u64 {
    30
}

fn default_runner_request_kind() -> String {
    "run_shell".to_string()
}

/// Default `transport` for `RunnerView` when deserializing views that
/// predate the transport field (e.g. older snapshots). Polling is the legacy
/// default.
fn default_transport_polling() -> String {
    "polling".to_string()
}

/// Model/user-authored raw shell command ceiling. Keep already-authored shell
/// programs executable without forcing a second model turn just to move the
/// same text into `run_script`; substantially larger typed programs still use
/// that 512 KiB path, while large literal data belongs in stdin/files/artifacts.
pub const RAW_SHELL_COMMAND_MAX_BYTES: usize = 64 * 1024;

/// Internal Control -> Runner raw-shell command envelope. Local explicit
/// `sh`/`bash` execution is selected structurally, so its command body stays
/// unexpanded. Session SSH compatibility still uses POSIX single-quote
/// escaping, whose worst case expands every authored byte 4x; retain an
/// additional fixed 1 KiB for wrapper syntax while staying well below the
/// typed-script payload ceiling.
pub const RAW_SHELL_WIRE_MAX_BYTES: usize = 4 * RAW_SHELL_COMMAND_MAX_BYTES + 1024;

/// Validate the internal raw-shell request envelope accepted by Control and
/// revalidated by the Runner. Model-facing authored commands use the smaller
/// `RAW_SHELL_COMMAND_MAX_BYTES` bound before any explicit-shell wrapper is
/// constructed.
pub fn validate_raw_shell_wire_command(command: &str) -> Result<(), String> {
    if command.trim().is_empty() {
        return Err("command cannot be empty".to_string());
    }
    if command.len() > RAW_SHELL_WIRE_MAX_BYTES {
        return Err(format!(
            "command is too long for the Runner wire envelope; maximum is {RAW_SHELL_WIRE_MAX_BYTES} bytes"
        ));
    }
    if command.contains('\0') {
        return Err("command cannot contain NUL bytes".to_string());
    }
    Ok(())
}
pub const VALIDATION_STEP_SPAWN_FAILED_CODE: &str = "validation_step_spawn_failed";
pub const VALIDATION_TOOL_UNAVAILABLE_CODE: &str = "validation_tool_unavailable";
/// The step ran, but the executor lost the ability to reap it — `waitpid`
/// answered with an error rather than a status. Distinct from a spawn
/// failure because the process did start, and distinct from a step failure
/// because nothing is known about how the step would have ended. Without its
/// own code it is indistinguishable from "the check failed", which blames the
/// project for the host's problem.
pub const VALIDATION_STEP_WAIT_FAILED_CODE: &str = "validation_step_wait_failed";

/// Return the canonical code when a validation result describes executor
/// infrastructure rather than a failed project check.
///
/// The runner uses this to avoid naming a failed check, the server protocol
/// validator uses it to accept that shape, and the connector uses it to
/// attribute the failure to the executor. Keeping the set here prevents those
/// three decisions from drifting apart.
pub fn validation_infrastructure_failure_code(error: &str) -> Option<&'static str> {
    match error {
        VALIDATION_STEP_SPAWN_FAILED_CODE => Some(VALIDATION_STEP_SPAWN_FAILED_CODE),
        VALIDATION_TOOL_UNAVAILABLE_CODE => Some(VALIDATION_TOOL_UNAVAILABLE_CODE),
        VALIDATION_STEP_WAIT_FAILED_CODE => Some(VALIDATION_STEP_WAIT_FAILED_CODE),
        _ => None,
    }
}

/// Raw additive protocol-generation advertisement carried by Runner registration.
///
/// This wire type deliberately permits future/unsupported numeric values so a new
/// peer can be rejected explicitly at Server ingress instead of being truncated or
/// guessed into a supported generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RunnerProtocolGenerationNumber(u16);

impl RunnerProtocolGenerationNumber {
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u16 {
        self.0
    }
}

pub const RUNNER_PROTOCOL_GENERATION_V2: RunnerProtocolGenerationNumber =
    RunnerProtocolGenerationNumber::new(2);

pub const RUNNER_QUIC_ALPN_V1: &str = "webcodex-runner/1";

/// Baseline bounded JSON payload size for typed computer requests carried in stdin.
pub const SHELL_COMPUTER_REQUEST_PAYLOAD_MAX_BYTES: usize = 4096;
/// Text input needs a larger wire envelope because valid caller text may expand
/// under JSON escaping while its decoded UTF-8 body remains capped at 2048 bytes.
pub const SHELL_COMPUTER_TEXT_INPUT_PAYLOAD_MAX_BYTES: usize = 16 * 1024;
/// Clipboard write allows a 16 KiB decoded UTF-8 body; JSON escaping can expand
/// control characters by up to six bytes each, so keep a separate bounded wire envelope.
pub const SHELL_COMPUTER_CLIPBOARD_WRITE_PAYLOAD_MAX_BYTES: usize = 128 * 1024;

pub fn shell_computer_request_payload_max_bytes(kind: &str) -> usize {
    if kind == "computer_input_text" {
        SHELL_COMPUTER_TEXT_INPUT_PAYLOAD_MAX_BYTES
    } else if kind == "computer_write_clipboard" {
        SHELL_COMPUTER_CLIPBOARD_WRITE_PAYLOAD_MAX_BYTES
    } else {
        SHELL_COMPUTER_REQUEST_PAYLOAD_MAX_BYTES
    }
}
pub const RUNNER_CONFIG_REQUEST_KIND: &str = "runner_config";
pub const RUNNER_CONFIG_REQUEST_MAX_BYTES: usize = 512;
pub const RUNNER_CONFIG_RESPONSE_MAX_BYTES: usize = 4096;
pub const RUNNER_CONFIG_RESTART_REQUIRED_FIELDS: &[&str] = &[
    "acp",
    "capabilities",
    "client_id",
    "display_name",
    "host_context",
    "hostname",
    "max_concurrent_jobs",
    "mcp_gateway",
    "owner",
    "poll_interval_ms",
    "project_registry_dir",
    "quic",
    "server_url",
    "token",
    "transport",
    "websocket_connect_timeout_secs",
];

/// Maximum summaries in one project-inventory page. Cardinality is bounded per
/// request rather than across the lifetime of a Runner.
pub const PROJECT_INVENTORY_PAGE_MAX_SUMMARIES: usize = 64;
/// Maximum serialized JSON bytes for one inventory page.
pub const PROJECT_INVENTORY_PAGE_MAX_SERIALIZED_BYTES: usize = 256 * 1024;
/// Maximum staged serialized inventory bytes for one in-progress snapshot. A
/// Runner that exceeds this remains live; only project inventory sync degrades.
pub const PROJECT_INVENTORY_SNAPSHOT_MAX_SERIALIZED_BYTES: usize = 16 * 1024 * 1024;
/// Opaque generation identifiers are deliberately small and never carry paths.
pub const PROJECT_INVENTORY_GENERATION_MAX_BYTES: usize = 96;
/// Incomplete server-side staging is discarded after this many seconds without
/// publishing a partial snapshot.
pub const PROJECT_INVENTORY_STAGING_TTL_SECS: i64 = 120;
/// Bound concurrent temporary inventory staging across one Server process.
pub const PROJECT_INVENTORY_MAX_CONCURRENT_SYNCS: usize = 8;

// Protocol facts only: catalog membership never enables a Runner implementation.
// Keep declaration order equal to the historical wire struct serialization order.
// Serde attributes are intentionally visible on each field for compatibility review.
macro_rules! runner_capabilities {
    ($( $(#[$doc:meta])* $variant:ident => $constant:ident($wire:literal),
        v2_baseline = $baseline:literal {
            $(#[$field_attr:meta])* pub $field:ident: bool = $default:expr;
        }
    )+) => {
        $( $(#[$doc])* pub const $constant: &str = $wire; )+

        /// Protocol identity, independent of whether a particular Runner implements it.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum RunnerCapabilityId { $( $variant, )+ }

        impl RunnerCapabilityId {
            pub const fn all() -> &'static [Self] { &[$(Self::$variant,)+] }

            pub const fn as_wire_name(self) -> &'static str {
                match self { $( Self::$variant => $constant, )+ }
            }

            pub fn from_wire_name(name: &str) -> Option<Self> {
                match name { $( $constant => Some(Self::$variant), )+ _ => None }
            }

            /// Frozen registration requirement, never implementation discovery.
            pub const fn is_v2_baseline(self) -> bool {
                match self { $( Self::$variant => $baseline, )+ }
            }
        }

        pub const RUNNER_CAPABILITY_NAMES: &[&str] = &[$($constant,)+];

        /// Every accepted generation-2 registration must explicitly enable these
        /// capabilities. Missing/false rejects registration; nothing is inferred.
        pub const RUNNER_PROTOCOL_GENERATION_V2_BASELINE_CAPABILITY_NAMES: &[&str] = &{
            let mut names = [""; 0 $(+ $baseline as usize)+];
            let mut index = 0;
            $( if $baseline { names[index] = $constant; index += 1; } )+
            let _ = index;
            names
        };

        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        pub struct RunnerCapabilities {
            $( $(#[$field_attr])* pub $field: bool, )+
        }

        impl Default for RunnerCapabilities {
            fn default() -> Self { Self { $( $field: $default, )+ } }
        }

        impl RunnerCapabilities {
            pub fn supports(&self, id: RunnerCapabilityId) -> bool {
                match id { $( RunnerCapabilityId::$variant => self.$field, )+ }
            }

            pub fn set(&mut self, id: RunnerCapabilityId, enabled: bool) {
                match id { $( RunnerCapabilityId::$variant => self.$field = enabled, )+ }
            }
        }
    };
}

runner_capabilities! {
    Shell => RUNNER_CAPABILITY_SHELL("shell"),
    v2_baseline = false {
        #[serde(default = "default_shell_true")]
        pub shell: bool = true;
    }
    /// Structured local `sh`/`bash` selection on raw shell requests. Missing on
    /// older Runners is false; current Servers fail closed rather than sending a
    /// POSIX `exec ... -c` wrapper to an unrelated configured shell.
    ExplicitShellSelection => RUNNER_CAPABILITY_EXPLICIT_SHELL_SELECTION("explicit_shell_selection"),
    v2_baseline = false {
        /// Additive structured selector for explicit local `sh`/`bash` raw shell
        /// execution. Missing on older Runners is false and is never inferred.
        #[serde(default, skip_serializing_if = "is_false")]
        pub explicit_shell_selection: bool = false;
    }
    BashLoginShell => RUNNER_CAPABILITY_BASH_LOGIN_SHELL("bash_login_shell"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub bash_login_shell: bool = false;
    }
    FileRead => RUNNER_CAPABILITY_FILE_READ("file_read"),
    v2_baseline = true {
        #[serde(default)]
        pub file_read: bool = false;
    }
    /// Native directory pagination; missing on older Runners means legacy full listing.
    FileListPage => RUNNER_CAPABILITY_FILE_LIST_PAGE("file_list_page"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub file_list_page: bool = false;
    }
    FileWrite => RUNNER_CAPABILITY_FILE_WRITE("file_write"),
    v2_baseline = true {
        #[serde(default)]
        pub file_write: bool = false;
    }
    /// The Runner implements a narrow internal project-artifact export chunk read
    /// that seeks and reads only the requested bounded segment. Missing on older
    /// Runners is false and must never be inferred from ordinary file_read.
    ArtifactExportChunkRead => RUNNER_CAPABILITY_ARTIFACT_EXPORT_CHUNK_READ("artifact_export_chunk_read"),
    v2_baseline = true {
        /// Internal bounded export-segment read that does not recompute whole-file
        /// MIME/SHA metadata. Missing on older Runners is false.
        #[serde(default, skip_serializing_if = "is_false")]
        pub artifact_export_chunk_read: bool = false;
    }
    /// The Runner computes artifact-export metadata for files above the whole-payload
    /// limit with bounded streaming I/O. This is separate from chunk-read support:
    /// older optimized-export Runners may advertise chunk reads while still
    /// materializing metadata up to the caller-provided bound.
    ArtifactExportStreamingMetadata => RUNNER_CAPABILITY_ARTIFACT_EXPORT_STREAMING_METADATA("artifact_export_streaming_metadata"),
    v2_baseline = true {
        /// Whole-file export metadata (size/SHA/MIME) is computed without loading
        /// the complete artifact into memory. Missing on older Runners is false and
        /// is never inferred from `artifact_export_chunk_read`.
        #[serde(default, skip_serializing_if = "is_false")]
        pub artifact_export_streaming_metadata: bool = false;
    }
    /// The Runner implements bounded, project-root-enforced structured file deletion.
    /// Missing on older Runners and false; never inferred from file_write, shell,
    /// protocol version, transport, or operating system.
    StructuredFileDelete => RUNNER_CAPABILITY_STRUCTURED_FILE_DELETE("structured_file_delete"),
    v2_baseline = true {
        /// Bounded structured file deletion with Runner-authoritative project-root
        /// containment and file-only semantics. Missing on older Runners is false.
        #[serde(default, skip_serializing_if = "is_false")]
        pub structured_file_delete: bool = false;
    }
    /// The Runner understands and enforces the optional 1-based exact occurrence
    /// selector in ApplyTextEditInput. Missing on older Runners is false and is
    /// never inferred from other file capabilities, protocol, build, transport, or OS.
    ApplyTextEditOccurrence => RUNNER_CAPABILITY_APPLY_TEXT_EDIT_OCCURRENCE("apply_text_edit_occurrence"),
    v2_baseline = true {
        /// Correct enforcement of ApplyTextEditInput.occurrence. Missing on older
        /// Runners is false and is never inferred from another capability.
        #[serde(default, skip_serializing_if = "is_false")]
        pub apply_text_edit_occurrence: bool = false;
    }
    /// The Runner can prove globally unique exact local edit targets against its
    /// current file content without requiring a historical whole-file SHA guard.
    /// Missing on older Runners is false and is never inferred from file_write,
    /// occurrence/line_scope support, protocol generation, build, transport, or OS.
    ApplyTextEditLocalGuardWithoutSha => RUNNER_CAPABILITY_APPLY_TEXT_EDIT_LOCAL_GUARD_WITHOUT_SHA("apply_text_edit_local_guard_without_sha"),
    v2_baseline = false {
        /// Globally unique exact local edits may omit expected_sha256. The Runner
        /// still fences preflight-to-mutation races with the planned source SHA.
        #[serde(default, skip_serializing_if = "is_false")]
        pub apply_text_edit_local_guard_without_sha: bool = false;
    }
    /// The Runner understands and enforces ApplyTextEditInput.line_scope as a
    /// 1-based inclusive full-match containment fence. Missing on older Runners is
    /// false and is never inferred from occurrence, protocol generation, file_write,
    /// version, transport, OS, or build identity.
    ApplyTextEditLineScope => RUNNER_CAPABILITY_APPLY_TEXT_EDIT_LINE_SCOPE("apply_text_edit_line_scope"),
    v2_baseline = false {
        /// Correct enforcement of ApplyTextEditInput.line_scope. Missing on older
        /// Runners is false and is never inferred from occurrence or generation.
        #[serde(default, skip_serializing_if = "is_false")]
        pub apply_text_edit_line_scope: bool = false;
    }
    /// The Runner understands deterministic revision-fenced whole-line replacement
    /// edits (`replace_range`). Missing on older Runners is false and is never
    /// inferred from line_scope support or protocol generation.
    ApplyTextEditRange => RUNNER_CAPABILITY_APPLY_TEXT_EDIT_RANGE("apply_text_edit_range"),
    v2_baseline = false {
        /// Deterministic 1-based inclusive whole-line replacement support.
        #[serde(default, skip_serializing_if = "is_false")]
        pub apply_text_edit_range: bool = false;
    }
    /// Runner enforces explicit bounded all-match cardinality against one original
    /// source snapshot. Missing on older Runners is false; never inferred.
    ApplyTextEditExpectedMatchCount => RUNNER_CAPABILITY_APPLY_TEXT_EDIT_EXPECTED_MATCH_COUNT("apply_text_edit_expected_match_count"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub apply_text_edit_expected_match_count: bool = false;
    }
    /// Authoritative Runner-side Codex Patch parsing plus bounded transactional apply.
    /// Missing on older Runners is false and is never inferred from file_write or
    /// protocol generation, so a new Server cannot send this request kind to an old Runner.
    ApplyPatch => RUNNER_CAPABILITY_APPLY_PATCH("apply_patch"),
    v2_baseline = false {
        /// Authoritative Codex-compatible patch parsing and transactional application.
        /// Missing on older Runners is false and never follows from generic file_write.
        #[serde(default, skip_serializing_if = "is_false")]
        pub apply_patch: bool = false;
    }
    /// Revision-fenced whole-file replacement in a transactional file batch.
    ApplyFileWrite => RUNNER_CAPABILITY_APPLY_FILE_WRITE("apply_file_write"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub apply_file_write: bool = false;
    }
    /// The Runner returns the complete trusted apply_patch patch-plan/match metadata
    /// required by the 0.4 success contract. Missing on older Runners is false; a
    /// current Server must reject apply_patch before dispatch rather than accepting a
    /// legacy success shape.
    ApplyPatchMatchMetadata => RUNNER_CAPABILITY_APPLY_PATCH_MATCH_METADATA("apply_patch_match_metadata"),
    v2_baseline = false {
        /// Complete per-chunk patch-plan/match metadata for successful apply_patch
        /// results. Missing on older Runners is false and never follows from apply_patch.
        #[serde(default, skip_serializing_if = "is_false")]
        pub apply_patch_match_metadata: bool = false;
    }
    /// The Runner understands the 0.4 model-facing apply_patch matching_mode enum
    /// (`first_match`, `unique`, `exact_unique`) and returns metadata bound to the
    /// requested mode. Missing on older Runners is false; current Servers fail
    /// closed instead of silently falling back to legacy permissive positioning.
    ApplyPatchMatchingMode => RUNNER_CAPABILITY_APPLY_PATCH_MATCHING_MODE("apply_patch_matching_mode"),
    v2_baseline = false {
        /// Current enum-based apply_patch positioning semantics. Missing on older
        /// Runners is false and must fail closed for current model-facing requests.
        #[serde(default, skip_serializing_if = "is_false")]
        pub apply_patch_matching_mode: bool = false;
    }
    Git => RUNNER_CAPABILITY_GIT("git"),
    v2_baseline = false {
        #[serde(default)]
        pub git: bool = false;
    }
    Jobs => RUNNER_CAPABILITY_JOBS("jobs"),
    v2_baseline = true {
        #[serde(default)]
        pub jobs: bool = false;
    }
    AsyncJobs => RUNNER_CAPABILITY_ASYNC_JOBS("async_jobs"),
    v2_baseline = true {
        #[serde(default)]
        pub async_jobs: bool = false;
    }
    AsyncShellJobs => RUNNER_CAPABILITY_ASYNC_SHELL_JOBS("async_shell_jobs"),
    v2_baseline = true {
        #[serde(default)]
        pub async_shell_jobs: bool = false;
    }
    /// Runner-side one-shot/background SSH shell execution for Workflow Session
    /// resources. This is deliberately separate from persistent SSH support: older
    /// runners must reject such a Session-bound SSH request rather than silently
    /// running it on their local project checkout.
    SshShell => RUNNER_CAPABILITY_SSH_SHELL("ssh_shell"),
    v2_baseline = false {
        /// The Runner can execute one-shot/background shell work through a Workflow
        /// Session's configured SSH resource. Missing on older runners fails closed.
        #[serde(default)]
        pub ssh_shell: bool = false;
    }
    /// Command-oriented, long-lived shell processes owned by one Workflow Session.
    /// Missing on older runners and therefore fails closed.
    PersistentShell => RUNNER_CAPABILITY_PERSISTENT_SHELL("persistent_shell"),
    v2_baseline = false {
        /// The Runner supports explicit Workflow Session persistent shells on its
        /// own host. This does not imply SSH or PTY support.
        #[serde(default)]
        pub persistent_shell: bool = false;
    }
    /// Long-lived persistent shells opened on a Workflow Session's SSH resource.
    /// This is additive to `persistent_shell` and independent of the one-shot
    /// `ssh_shell` capability; older runners that predate it must reject the request
    /// rather than silently opening a local shell.
    SshPersistentShell => RUNNER_CAPABILITY_SSH_PERSISTENT_SHELL("ssh_persistent_shell"),
    v2_baseline = false {
        /// The Runner can open a long-lived persistent shell on a Workflow Session's
        /// SSH resource. Missing on older runners fails closed; this is independent
        /// of `ssh_shell` and is never inferred from another capability combination.
        #[serde(default)]
        pub ssh_persistent_shell: bool = false;
    }
    StructuredValidationArgv => RUNNER_CAPABILITY_STRUCTURED_VALIDATION_ARGV("structured_validation_argv"),
    v2_baseline = true {
        /// Validation plans use a fixed executable plus argv, never shell text.
        /// Missing on older Runners and therefore fail-closed.
        #[serde(default)]
        pub structured_validation_argv: bool = false;
    }
    /// The Runner preserves the optional Cargo test-count postcondition in durable
    /// validation Job metadata and returns it unchanged through reconciliation.
    /// Missing on older Runners is false; Control must not start a validation Job
    /// whose assertion could disappear after a Server restart.
    StructuredCargoTestCountAssertion => RUNNER_CAPABILITY_STRUCTURED_CARGO_TEST_COUNT_ASSERTION("structured_cargo_test_count_assertion"),
    v2_baseline = true {
        /// Durable round-trip support for Cargo test-count postconditions.
        #[serde(default, skip_serializing_if = "is_false")]
        pub structured_cargo_test_count_assertion: bool = false;
    }
    /// The Runner durably preserves explicit Cargo validation execution-policy
    /// metadata (`require_tests` / `no_run`) through the Job lifecycle and
    /// reconciliation. Older Runners already advertised the count-assertion
    /// capability, so this is a separate additive rolling-upgrade fence and is
    /// never inferred from protocol generation or other structured validation bits.
    StructuredCargoTestExecutionPolicy => RUNNER_CAPABILITY_STRUCTURED_CARGO_TEST_EXECUTION_POLICY("structured_cargo_test_execution_policy"),
    v2_baseline = false {
        /// Durable round-trip support for explicit Cargo execution-policy metadata.
        /// Missing on older Runners is false and is never inferred from the count
        /// assertion capability, structured validation argv, or protocol generation.
        #[serde(default, skip_serializing_if = "is_false")]
        pub structured_cargo_test_execution_policy: bool = false;
    }
    /// The Runner accepts Cargo test validation argv containing the first-class
    /// `--lib` selector. Older Runners may already support structured Cargo argv
    /// without this additive selector, so newer Servers must fence it explicitly.
    StructuredCargoTestLib => RUNNER_CAPABILITY_STRUCTURED_CARGO_TEST_LIB("structured_cargo_test_lib"),
    v2_baseline = false {
        /// Additive canonical Cargo test `--lib` argv support. Missing on older
        /// Runners is false and is never inferred from generic structured argv.
        #[serde(default, skip_serializing_if = "is_false")]
        pub structured_cargo_test_lib: bool = false;
    }
    /// The Runner accepts one canonical Cargo check validation step containing
    /// repeated `-p <package>` selectors. Older Runners accepted at most one
    /// package even when they advertised generic structured validation argv.
    StructuredCargoCheckPackages => RUNNER_CAPABILITY_STRUCTURED_CARGO_CHECK_PACKAGES("structured_cargo_check_packages"),
    v2_baseline = false {
        /// Additive canonical Cargo check support for repeated `-p` selectors in
        /// one validation argv. Missing on older Runners is false and is never
        /// inferred from generic structured validation support.
        #[serde(default, skip_serializing_if = "is_false")]
        pub structured_cargo_check_packages: bool = false;
    }
    /// The Runner accepts the canonical machine-readable `go test -json` validation
    /// shape. Older implementations may support only the historical fixed `./...`
    /// scope; expanded caller-selected packages are fenced separately.
    StructuredGoTestJson => RUNNER_CAPABILITY_STRUCTURED_GO_TEST_JSON("structured_go_test_json"),
    v2_baseline = true {
        /// Machine-readable canonical `go test -json` validation. Older Runners may
        /// support only the historical fixed `./...` scope; focused package argv is
        /// an independent additive capability.
        #[serde(default, skip_serializing_if = "is_false")]
        pub structured_go_test_json: bool = false;
    }
    /// Runner-owned project validation gateway. Missing on older Runners is false.
    ProjectValidation => RUNNER_CAPABILITY_PROJECT_VALIDATION("project_validation_v1"),
    v2_baseline = false {
        #[serde(default)]
        pub project_validation_v1: bool = false;
    }
    /// Runner-owned Cargo Clippy lint, including scope and locked policy.
    ProjectValidationRustClippy => RUNNER_CAPABILITY_PROJECT_VALIDATION_RUST_CLIPPY("project_validation_rust_clippy_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_validation_rust_clippy_v1: bool = false;
    }
    /// Cargo Clippy dependency resolution with --offline, independent of locked.
    ProjectValidationRustClippyOffline => RUNNER_CAPABILITY_PROJECT_VALIDATION_RUST_CLIPPY_OFFLINE("project_validation_rust_clippy_offline_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_validation_rust_clippy_offline_v1: bool = false;
    }
    /// Runner-owned project build planning plus typed StartBuild admission.
    /// Missing on older Runners is false and must fail closed.
    ProjectBuild => RUNNER_CAPABILITY_PROJECT_BUILD("project_build_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_build_v1: bool = false;
    }
    /// Typed Rust profiles/targets and opt-in bounded artifact observation.
    ProjectBuildRustOptions => RUNNER_CAPABILITY_PROJECT_BUILD_RUST_OPTIONS("project_build_rust_options_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_build_rust_options_v1: bool = false;
    }
    /// Manifest-declared Node build with bounded canonical manager argv.
    ProjectBuildNode => RUNNER_CAPABILITY_PROJECT_BUILD_NODE("project_build_node_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_build_node_v1: bool = false;
    }
    /// Owned per-Job Vitest/Jest JSON reports and durable test counts.
    ProjectValidationNodeJson => RUNNER_CAPABILITY_PROJECT_VALIDATION_NODE_JSON("project_validation_node_json_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_validation_node_json_v1: bool = false;
    }
    /// Python packaging through an existing interpreter and installed build frontend.
    ProjectBuildPython => RUNNER_CAPABILITY_PROJECT_BUILD_PYTHON("project_build_python_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_build_python_v1: bool = false;
    }
    /// Complete bounded project formatting lifecycle. Planning support alone
    /// must never advertise this capability; older Runners default to false.
    ProjectFormat => RUNNER_CAPABILITY_PROJECT_FORMAT("project_format_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_format_v1: bool = false;
    }
    /// Additive Go stdin/stdout formatting profile. Older formatting Runners
    /// cannot decode this request/profile and must not receive it.
    ProjectFormatGo => RUNNER_CAPABILITY_PROJECT_FORMAT_GO("project_format_go_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_format_go_v1: bool = false;
    }
    /// Additive portable dependency policy for project build/validation gateways.
    /// Missing on older Runners is false; policy-bearing plans must fail closed.
    ProjectDependencyPolicy => RUNNER_CAPABILITY_PROJECT_DEPENDENCY_POLICY("project_dependency_policy_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_dependency_policy_v1: bool = false;
    }
    /// Explicit Cargo offline dependency resolution for project validation.
    /// Older Runner versions reject requests requiring this additive contract.
    ProjectDependencyResolutionOffline => RUNNER_CAPABILITY_PROJECT_DEPENDENCY_RESOLUTION_OFFLINE("project_dependency_resolution_offline_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_dependency_resolution_offline_v1: bool = false;
    }
    /// Go project lifecycle gateways execute in Runner-owned single-module mode.
    /// The Runner forces GO111MODULE=on and GOWORK=off after shell/profile environment
    /// preparation so ambient module/workspace mode cannot change the planned graph.
    ProjectGoSingleModule => RUNNER_CAPABILITY_PROJECT_GO_SINGLE_MODULE("project_go_single_module_v1"),
    v2_baseline = false {
        /// Additive project_build/project_validate Go execution semantics. Missing
        /// on older Runners is false and must fail closed at typed Job admission.
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_go_single_module_v1: bool = false;
    }
    /// The Runner understands the additive portable package scope carried by
    /// project validation requests. Older project_validation_v1 Runners reject
    /// scoped requests before dispatch rather than interpreting an unknown field.
    ProjectValidationPackageScope => RUNNER_CAPABILITY_PROJECT_VALIDATION_PACKAGE_SCOPE("project_validation_package_scope_v1"),
    v2_baseline = false {
        /// Additive bounded package scope for project validation. Missing on older
        /// project_validation_v1 Runners is false and must fail closed before a
        /// scoped planning request is sent.
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_validation_package_scope_v1: bool = false;
    }
    /// Portable all-packages intent shared by project_build/project_validate.
    /// Missing on older Runners is false and is never inferred from package scope.
    ProjectAllPackages => RUNNER_CAPABILITY_PROJECT_ALL_PACKAGES("project_all_packages_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_all_packages_v1: bool = false;
    }
    /// Exact Cargo package exclusions within a proven Project workspace.
    /// Older Runners must reject these scoped requests before planning dispatch
    /// and again at typed Job admission.
    ProjectWorkspaceExclusions => RUNNER_CAPABILITY_PROJECT_WORKSPACE_EXCLUSIONS("project_workspace_exclusions_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_workspace_exclusions_v1: bool = false;
    }
    /// Additive test filtering and evidence policy on project_validate. Never
    /// inferred from generic validation or existing package-scope support.
    ProjectValidationTestOptions => RUNNER_CAPABILITY_PROJECT_VALIDATION_TEST_OPTIONS("project_validation_test_options_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_validation_test_options_v1: bool = false;
    }
    /// Python/pytest project validation, including its bounded argv, native
    /// interpreter preflight and durable evidence policy. Tool installation is
    /// unrelated to this protocol capability and is never performed automatically.
    ProjectValidationPythonPytest => RUNNER_CAPABILITY_PROJECT_VALIDATION_PYTHON_PYTEST("project_validation_python_pytest_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_validation_python_pytest_v1: bool = false;
    }
    /// Read-only project Ruff check/format with pinned local configuration,
    /// exact Python preflight and independent evidence identities.
    ProjectValidationPythonRuff => RUNNER_CAPABILITY_PROJECT_VALIDATION_PYTHON_RUFF("project_validation_python_ruff_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_validation_python_ruff_v1: bool = false;
    }
    /// Bounded Node native project-script check, with Runner-owned manifest,
    /// exact Node probe, selected-script identity and durable Job admission.
    ProjectValidationNodeScriptCheck => RUNNER_CAPABILITY_PROJECT_VALIDATION_NODE_SCRIPT_CHECK("project_validation_node_script_check_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_validation_node_script_check_v1: bool = false;
    }
    /// Dedicated Node native TAP project-test execution; never inferred from
    /// Node script-check support or generic Project Validation capability.
    ProjectValidationNodeTap => RUNNER_CAPABILITY_PROJECT_VALIDATION_NODE_TAP("project_validation_node_tap_v1"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_validation_node_tap_v1: bool = false;
    }
    /// The Runner understands the first-class model-facing `go_test` tool identity
    /// and its durable `ShellJobValidationMetadata` contract. This is deliberately
    /// separate from Go JSON parsing support: older Runners may advertise
    /// `structured_go_test_json` for Connector validation without understanding
    /// first-class `validation.tool = "go_test"` metadata.
    StructuredGoTestTool => RUNNER_CAPABILITY_STRUCTURED_GO_TEST_TOOL("structured_go_test_tool"),
    v2_baseline = true {
        /// First-class `go_test` tool plus its durable validation metadata identity.
        /// Missing on older Runners and false; never inferred from Go JSON parsing,
        /// generic structured validation, protocol version, or executable presence.
        #[serde(default, skip_serializing_if = "is_false")]
        pub structured_go_test_tool: bool = false;
    }
    /// The Runner accepts the expanded first-class `go_test` argv shape with
    /// caller-selected bounded project-relative package patterns. Older Runners
    /// already advertised the JSON/tool capabilities for fixed `./...`, so this
    /// must remain a separate additive rolling-upgrade fence.
    StructuredGoTestPackages => RUNNER_CAPABILITY_STRUCTURED_GO_TEST_PACKAGES("structured_go_test_packages"),
    v2_baseline = true {
        /// Expanded first-class `go_test` package argv beyond the historical fixed
        /// `./...` shape. Missing on older Runners and false; never inferred from
        /// the existing Go JSON or first-class tool capabilities.
        #[serde(default, skip_serializing_if = "is_false")]
        pub structured_go_test_packages: bool = false;
    }
    /// General model-facing native process execution with a typed executable and
    /// argv. This is deliberately independent from structured Cargo validation:
    /// older Runners may support validation argv without accepting arbitrary
    /// process argv.
    StructuredProcessArgv => RUNNER_CAPABILITY_STRUCTURED_PROCESS_ARGV("structured_process_argv"),
    v2_baseline = true {
        /// General native executable + argv requests. Missing on older Runners and
        /// therefore false; the Server must fail closed without a shell fallback.
        #[serde(default)]
        pub structured_process_argv: bool = false;
    }
    /// Model-facing bounded script content carried as typed protocol data. This is
    /// deliberately independent from raw shell and native process argv support:
    /// older Runners must fail closed rather than interpreting script text through
    /// the legacy command channel.
    StructuredScriptPayload => RUNNER_CAPABILITY_STRUCTURED_SCRIPT_PAYLOAD("structured_script_payload"),
    v2_baseline = true {
        /// Bounded typed script payloads executed from Runner-owned temporary
        /// files. Missing on older Runners and therefore false; this is never
        /// inferred from shell, validation argv, or process argv support.
        #[serde(default)]
        pub structured_script_payload: bool = false;
    }
    /// The Runner understands the additive `javascript` semantic language in typed
    /// `run_script` payloads. Older generation-2 Runners already advertise
    /// `structured_script_payload` while accepting only sh/bash/PowerShell, so this
    /// remains a separate rolling-upgrade fence. It describes script protocol
    /// semantics, not local Node.js executable availability.
    StructuredScriptJavascript => RUNNER_CAPABILITY_STRUCTURED_SCRIPT_JAVASCRIPT("structured_script_javascript"),
    v2_baseline = false {
        /// Additive typed-script support for the canonical `javascript` language.
        /// Missing on older Runners is false and is never inferred from
        /// `structured_script_payload` or protocol generation. Node availability is
        /// resolved separately at execution time.
        #[serde(default, skip_serializing_if = "is_false")]
        pub structured_script_javascript: bool = false;
    }
    /// The Runner understands the additive `typescript` semantic language in typed
    /// `run_script` payloads. Older Runners may understand generic typed scripts or
    /// JavaScript without understanding this newer wire enum variant. This bit
    /// describes protocol semantics, not local Node.js executable/version support.
    StructuredScriptTypescript => RUNNER_CAPABILITY_STRUCTURED_SCRIPT_TYPESCRIPT("structured_script_typescript"),
    v2_baseline = false {
        /// Additive typed-script support for the canonical `typescript` language.
        /// Missing on older Runners is false and is never inferred from the generic
        /// typed-script/JavaScript bits or protocol generation. Node availability
        /// and native TypeScript support are resolved separately at execution time.
        #[serde(default, skip_serializing_if = "is_false")]
        pub structured_script_typescript: bool = false;
    }
    /// Additive typed Python script language; missing on older Runners is false.
    StructuredScriptPython => RUNNER_CAPABILITY_STRUCTURED_SCRIPT_PYTHON("structured_script_python"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub structured_script_python: bool = false;
    }
    /// Runner-owned WebCodex-generated POSIX programs execute through an explicit
    /// internal runtime instead of the configured interactive shell. Missing on
    /// older Runners is false so Control never sends the dedicated request kind to
    /// a Runner that could fall through to legacy shell dispatch.
    InternalPosixScript => RUNNER_CAPABILITY_INTERNAL_POSIX_SCRIPT("internal_posix_script"),
    v2_baseline = true {
        /// Dedicated server-generated POSIX script request kind. Missing on older
        /// Runners is false and is never inferred from raw shell or typed public
        /// script support.
        #[serde(default, skip_serializing_if = "is_false")]
        pub internal_posix_script: bool = false;
    }
    /// Durable Job execution for both typed native processes and typed script
    /// payloads. This is deliberately independent from the synchronous structured
    /// execution and legacy async-shell capabilities: older B1/B2 Runners may
    /// advertise those capabilities without understanding typed Job starts.
    StructuredExecutionJobs => RUNNER_CAPABILITY_STRUCTURED_EXECUTION_JOBS("structured_execution_jobs"),
    v2_baseline = true {
        /// Typed process and typed script requests can execute as durable Jobs.
        /// Missing on older Runners and therefore false; it is never inferred from
        /// any synchronous structured-execution or async-shell capability.
        #[serde(default)]
        pub structured_execution_jobs: bool = false;
    }
    /// Explicit opt-in pipe-input Jobs. Never infer this additive feature from
    /// generation 2, ordinary structured execution, or persistent shells.
    JobProcessInput => RUNNER_CAPABILITY_JOB_PROCESS_INPUT("job_process_input_v1"),
    v2_baseline = false {
        #[serde(default, rename = "job_process_input_v1", skip_serializing_if = "is_false")]
        pub job_process_input: bool = false;
    }
    DetachedProcessJobs => RUNNER_CAPABILITY_DETACHED_PROCESS_JOBS("detached_process_jobs"),
    v2_baseline = false {
        /// Durable detached native-process ownership handoff. This is an additive
        /// authority fence and is never implied by structured_process_argv or
        /// structured_execution_jobs.
        #[serde(default, skip_serializing_if = "is_false")]
        pub detached_process_jobs: bool = false;
    }
    /// Explicit capability for Runner-side read-only LSP navigation. Missing on
    /// older Runners and defaults to `false` so the server never dispatches typed
    /// LSP requests to Runners that cannot handle them.
    LspReadOnlyNavigation => RUNNER_CAPABILITY_LSP_READ_ONLY_NAVIGATION("lsp_read_only_navigation"),
    v2_baseline = true {
        /// Read-only semantic navigation via constrained Runner language-server
        /// profiles. Defaults to false for wire compatibility with older Runners.
        #[serde(default)]
        pub lsp_read_only_navigation: bool = false;
    }
    /// Bounded typed call-hierarchy traversal. Missing on older Runners and false;
    /// never inferred from general LSP navigation or protocol version.
    LspCallHierarchy => RUNNER_CAPABILITY_LSP_CALL_HIERARCHY("lsp_call_hierarchy"),
    v2_baseline = true {
        /// The Runner implements the bounded typed call-hierarchy operation.
        #[serde(default)]
        pub lsp_call_hierarchy: bool = false;
    }
    ProjectLifecycle => RUNNER_CAPABILITY_PROJECT_LIFECYCLE("project_lifecycle"),
    v2_baseline = true {
        /// Structured project enable/disable/unregister requests. Missing on older
        /// runners and therefore fail-closed.
        #[serde(default)]
        pub project_lifecycle: bool = false;
    }
    /// Additive, revision-guarded Project allow_patch updates. An older Runner
    /// can advertise project_lifecycle without understanding this wire kind.
    ProjectSettingsUpdate => RUNNER_CAPABILITY_PROJECT_SETTINGS_UPDATE("project_settings_update"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub project_settings_update: bool = false;
    }
    /// Resolve an absolute canonical project path to an existing registration or
    /// atomically persist a new project registration record. Missing on older runners and
    /// therefore fails closed.
    ProjectPathRegistration => RUNNER_CAPABILITY_PROJECT_PATH_REGISTRATION("project_path_registration"),
    v2_baseline = true {
        /// The Runner can resolve an absolute canonical project path or
        /// atomically register it. Missing on older runners and therefore
        /// fail-closed.
        #[serde(default)]
        pub project_path_registration: bool = false;
    }
    /// Runner-owned managed detached-worktree bootstrap. The Runner resolves the
    /// source/ref and owns the filesystem destination; missing on older Runners is
    /// false and is never inferred from generic Git or path-registration support.
    ManagedWorktree => RUNNER_CAPABILITY_MANAGED_WORKTREE("managed_worktree"),
    v2_baseline = false {
        /// Closed Runner-owned worktree/bootstrap mutation capability. Older
        /// Runners fail closed instead of falling back to Server-side Git/path work.
        #[serde(default, skip_serializing_if = "is_false")]
        pub managed_worktree: bool = false;
    }
    /// Runner-global Skill catalog observation, exact resolution, and source-pinned read.
    /// Configured and managed sources share this cross-process runtime capability.
    SkillRuntime => RUNNER_CAPABILITY_SKILL_RUNTIME("skill_runtime"),
    v2_baseline = false {
        /// Runner-local Skill catalog observation, exact resolution, and source-pinned reads.
        #[serde(default, skip_serializing_if = "is_false")]
        pub skill_runtime: bool = false;
    }
    /// Source-pinned digest and byte size of a complete executable Skill resource.
    SkillResourceMetadata => RUNNER_CAPABILITY_SKILL_RESOURCE_METADATA("skill_resource_metadata"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub skill_resource_metadata: bool = false;
    }
    /// Runner-owned package-context execution for trusted Skill resources.
    /// Missing on older Runners is false; never infer it from generic process support.
    SkillResourceExecution => RUNNER_CAPABILITY_SKILL_RESOURCE_EXECUTION("skill_resource_execution"),
    v2_baseline = false {
        /// Runner-owned trusted Skill package execution context.
        #[serde(default, skip_serializing_if = "is_false")]
        pub skill_resource_execution: bool = false;
    }
    /// Runner-global managed Skill lifecycle and revision inventory. This is an
    /// independent consequential capability and is never inferred from Skill runtime access.
    SkillManagement => RUNNER_CAPABILITY_SKILL_MANAGEMENT("skill_management"),
    v2_baseline = false {
        /// Managed Skill lifecycle/revision management. Independent from runtime reads.
        #[serde(default, skip_serializing_if = "is_false")]
        pub skill_management: bool = false;
    }
    /// Runner-owned Browser observation. Missing on older Runners is false;
    /// never inferred from OS, protocol, shell or Computer capabilities.
    BrowserObserve => RUNNER_CAPABILITY_BROWSER_OBSERVE("browser_observe"),
    v2_baseline = false {
        /// Runner-owned Browser observation. Missing on older Runners is false and
        /// never follows from OS/protocol/shell/Computer capabilities.
        #[serde(default, skip_serializing_if = "is_false")]
        pub browser_observe: bool = false;
    }
    /// Runner-owned Browser effects against opaque Browser/Page/Element identities.
    /// Missing on older Runners is false and is never inferred from Browser observation,
    /// Computer control, OS identity, protocol generation, or shell support.
    BrowserControl => RUNNER_CAPABILITY_BROWSER_CONTROL("browser_control"),
    v2_baseline = false {
        /// Runner-owned Browser control excluding process launch.
        #[serde(default, skip_serializing_if = "is_false")]
        pub browser_control: bool = false;
    }
    /// The Runner projects exact per-element Browser actions from the current semantic
    /// snapshot and enforces the same action admission before each element effect.
    /// Missing on older Runners is false and is never inferred from browser_control.
    BrowserElementActionAdmission => RUNNER_CAPABILITY_BROWSER_ELEMENT_ACTION_ADMISSION("browser_element_action_admission"),
    v2_baseline = false {
        /// Exact snapshot-advertised element action admission. Missing on older Runners
        /// is false and never follows from generic Browser observation/control.
        #[serde(default, skip_serializing_if = "is_false")]
        pub browser_element_action_admission: bool = false;
    }
    /// Bounded semantic filtering before snapshot pagination.
    BrowserSemanticQuery => RUNNER_CAPABILITY_BROWSER_SEMANTIC_QUERY("browser_semantic_query"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub browser_semantic_query: bool = false;
    }
    /// Bounded custom choice/path and date operations with composite-effect readback.
    /// Older Runners must reject these operations before any batch effect.
    BrowserComplexControls => RUNNER_CAPABILITY_BROWSER_COMPLEX_CONTROLS("browser_complex_controls"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub browser_complex_controls: bool = false;
    }
    /// Bounded same-snapshot Browser batches with fail-stop partial-effect receipts.
    BrowserBatch => RUNNER_CAPABILITY_BROWSER_BATCH("browser_batch"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub browser_batch: bool = false;
    }
    /// Runner-owned creation of an ephemeral Chromium-family Browser runtime. Missing
    /// on older Runners is false and is never inferred from executable/platform facts.
    BrowserLaunch => RUNNER_CAPABILITY_BROWSER_LAUNCH("browser_launch"),
    v2_baseline = false {
        /// Runner-owned launch of ephemeral Chromium-family runtimes.
        #[serde(default, skip_serializing_if = "is_false")]
        pub browser_launch: bool = false;
    }
    BrowserExtensionBridge => RUNNER_CAPABILITY_BROWSER_EXTENSION_BRIDGE("browser_extension_bridge"),
    v2_baseline = false {
        /// Live Runner-owned authenticated Native Messaging bridge, not raw CDP attach.
        #[serde(default, skip_serializing_if = "is_false")]
        pub browser_extension_bridge: bool = false;
    }
    BrowserManagedProfile => RUNNER_CAPABILITY_BROWSER_MANAGED_PROFILE("browser_managed_profile"),
    v2_baseline = false {
        /// Explicit, named, private persistent Browser profiles; not inferred from launch.
        #[serde(default, skip_serializing_if = "is_false")]
        pub browser_managed_profile: bool = false;
    }
    BrowserSurfaceHandoff => RUNNER_CAPABILITY_BROWSER_SURFACE_HANDOFF("browser_surface_handoff"),
    v2_baseline = false {
        /// Exact live Browser process to native Computer surface correlation.
        #[serde(default, skip_serializing_if = "is_false")]
        pub browser_surface_handoff: bool = false;
    }
    BrowserUserHandoff => RUNNER_CAPABILITY_BROWSER_USER_HANDOFF("browser_user_handoff"),
    v2_baseline = false {
        /// Exact managed visible Browser human handoff with automatic input fencing.
        #[serde(default, skip_serializing_if = "is_false")]
        pub browser_user_handoff: bool = false;
    }
    ComputerObserve => RUNNER_CAPABILITY_COMPUTER_OBSERVE("computer_observe"),
    v2_baseline = false {
        /// Native read-only desktop/window observation. Missing on older Runners
        /// and therefore fail-closed.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_observe: bool = false;
    }
    /// Bounded installed-application discovery. Missing on older Runners is false
    /// and is never inferred from desktop observation or launch authority.
    ComputerApplicationDiscovery => RUNNER_CAPABILITY_COMPUTER_APPLICATION_DISCOVERY("computer_application_discovery"),
    v2_baseline = false {
        /// The Runner can return a bounded process-local installed-application list.
        /// Missing on older Runners is false and never follows from observation.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_application_discovery: bool = false;
    }
    /// Exact native application launch for a fresh opaque discovery handle. Missing
    /// on older Runners is false and is never inferred from discovery or control.
    ComputerApplicationLaunch => RUNNER_CAPABILITY_COMPUTER_APPLICATION_LAUNCH("computer_application_launch"),
    v2_baseline = false {
        /// The Runner can submit an exact native launch for a fresh application_id.
        /// Missing on older Runners is false and never follows from discovery/control.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_application_launch: bool = false;
    }
    /// Exact full-display discovery and snapshot observation. Missing on older
    /// Runners is false and is never inferred from window observation, region
    /// snapshots, or platform identity.
    ComputerDisplayObserve => RUNNER_CAPABILITY_COMPUTER_DISPLAY_OBSERVE("computer_display_observe"),
    v2_baseline = false {
        /// The Runner can discover exact native displays and snapshot one fresh
        /// opaque display handle. Missing is false and never follows from window observation.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_display_observe: bool = false;
    }
    /// Snapshot-fenced exact coordinate pointer input. Missing on older Runners is
    /// false and is never inferred from control, display observation, or platform.
    ComputerPointerControl => RUNNER_CAPABILITY_COMPUTER_POINTER_CONTROL("computer_pointer_control"),
    v2_baseline = false {
        /// The Runner implements snapshot-fenced exact coordinate pointer input.
        /// Missing on older Runners is false and never follows from other Computer capabilities.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_pointer_control: bool = false;
    }
    /// Native bounded Unicode-text clipboard observation. Missing is false and is never
    /// inferred from Computer read/control/platform capabilities.
    ComputerClipboardRead => RUNNER_CAPABILITY_COMPUTER_CLIPBOARD_READ("computer_clipboard_read"),
    v2_baseline = false {
        /// The Runner supports bounded native Unicode-text clipboard observation.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_clipboard_read: bool = false;
    }
    /// Native bounded Unicode-text clipboard replacement. Missing is false and is never
    /// inferred from clipboard read or other Computer effect capabilities.
    ComputerClipboardWrite => RUNNER_CAPABILITY_COMPUTER_CLIPBOARD_WRITE("computer_clipboard_write"),
    v2_baseline = false {
        /// The Runner supports bounded native Unicode-text clipboard replacement.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_clipboard_write: bool = false;
    }
    /// Bounded surface-relative region/downscale snapshot requests. Missing on older
    /// Runners is false and is never inferred from whole-window observation support.
    ComputerSnapshotRegion => RUNNER_CAPABILITY_COMPUTER_SNAPSHOT_REGION("computer_snapshot_region"),
    v2_baseline = false {
        /// The Runner supports bounded region/max-output snapshot transforms while
        /// preserving the existing whole-window snapshot wire for older Runners.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_snapshot_region: bool = false;
    }
    /// Native read-only semantic accessibility inspection. Missing on older Runners
    /// is false and is never inferred from screenshot/window observation.
    ComputerAccessibilityObserve => RUNNER_CAPABILITY_COMPUTER_ACCESSIBILITY_OBSERVE("computer_accessibility_observe"),
    v2_baseline = false {
        /// Native read-only semantic accessibility inspection. Missing on older
        /// Runners is false; future computer control requires a distinct capability.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_accessibility_observe: bool = false;
    }
    /// Native read-only normalized state for one exact observed Accessibility element.
    /// Missing on older Runners is false and is never inferred from tree observation.
    ComputerElementState => RUNNER_CAPABILITY_COMPUTER_ELEMENT_STATE("computer_element_state"),
    v2_baseline = false {
        /// The Runner can revalidate one exact element and return normalized read-only
        /// affordances without exposing its true value. Missing on older Runners is false.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_element_state: bool = false;
    }
    /// Software support for local input gating, independently of helper readiness.
    ComputerLocalControl => RUNNER_CAPABILITY_COMPUTER_LOCAL_CONTROL("computer_local_control"),
    v2_baseline = false {
        /// Local input gate and version-fenced Computer requests. This reports
        /// support; an unavailable helper does not supply an execution epoch.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_local_control: bool = false;
    }
    /// Native bounded accessibility control. Missing on older Runners is false
    /// and is never inferred from observation or local gate support.
    ComputerControl => RUNNER_CAPABILITY_COMPUTER_CONTROL("computer_control"),
    v2_baseline = false {
        /// Native bounded accessibility control. Missing on older Runners is false
        /// and never follows from desktop or accessibility observation authority.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_control: bool = false;
    }
    /// Native Windows replacement selection; never inferred from general control.
    ComputerSelection => RUNNER_CAPABILITY_COMPUTER_SELECTION("computer_selection"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_selection: bool = false;
    }
    /// Windows single-increment scrolling on an exact observed UIA container.
    /// Missing on older Runners is false and never follows from general control.
    ComputerScroll => RUNNER_CAPABILITY_COMPUTER_SCROLL("computer_scroll"),
    v2_baseline = false {
        /// Single bounded ScrollPattern increment on an exact Windows container.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_scroll: bool = false;
    }
    /// Native semantic scroll-to-visible on one exact observed Accessibility element.
    ComputerScrollToElement => RUNNER_CAPABILITY_COMPUTER_SCROLL_TO_ELEMENT("computer_scroll_to_element"),
    v2_baseline = false {
        /// The Runner can semantically scroll one exact observed Accessibility element
        /// into view. Missing on older Runners is false and never follows from control.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_scroll_to_element: bool = false;
    }
    /// Native closed-vocabulary key input to one exact already-focused window surface.
    /// Missing on older Runners is false and is never inferred from computer_control.
    ComputerKeyInput => RUNNER_CAPABILITY_COMPUTER_KEY_INPUT("computer_key_input"),
    v2_baseline = false {
        /// The Runner can post one closed navigation/action key to one exact already-focused
        /// native window. Missing on older Runners is false and never follows from control.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_key_input: bool = false;
    }
    /// Windows-only Ctrl+J/Ctrl+P through the existing key-input operation.
    /// The original key-input capability never implies this additive chord set.
    ComputerLetterShortcuts => RUNNER_CAPABILITY_COMPUTER_LETTER_SHORTCUTS("computer_letter_shortcuts"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_letter_shortcuts: bool = false;
    }
    /// General Windows single-key chords; neither navigation nor the legacy
    /// Ctrl+J/Ctrl+P capability implies this larger vocabulary or chord set.
    ComputerKeyChords => RUNNER_CAPABILITY_COMPUTER_KEY_CHORDS("computer_key_chords"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_key_chords: bool = false;
    }
    /// Native exact-window activation/raise. Missing on older Runners is false and
    /// is never inferred from accessibility control, observation, or platform.
    ComputerWindowActivate => RUNNER_CAPABILITY_COMPUTER_WINDOW_ACTIVATE("computer_window_activate"),
    v2_baseline = false {
        /// The Runner can activate/raise one exact previously observed native window.
        /// Missing on older Runners is false and never follows from computer_control.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_window_activate: bool = false;
    }
    /// Opt-in Windows minimized-window inventory and surface metadata.
    ComputerMinimizedWindows => RUNNER_CAPABILITY_COMPUTER_MINIMIZED_WINDOWS("computer_minimized_windows"),
    v2_baseline = false {
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_minimized_windows: bool = false;
    }
    /// Native bounded Accessibility text input. Missing on older Runners is false
    /// and is never inferred from accessibility observation or computer control.
    ComputerTextInput => RUNNER_CAPABILITY_COMPUTER_TEXT_INPUT("computer_text_input"),
    v2_baseline = false {
        /// The Runner implements bounded native Accessibility text input. Missing on
        /// older Runners is false and never follows from computer_control.
        #[serde(default, skip_serializing_if = "is_false")]
        pub computer_text_input: bool = false;
    }
    /// Same-process async job recovery across server restarts and transport
    /// reconnects. Missing on older Runners defaults to false.
    JobStateReconciliation => RUNNER_CAPABILITY_JOB_STATE_RECONCILIATION("job_state_reconciliation"),
    v2_baseline = false {
        /// Retains bounded active/recent terminal job snapshots and submits a
        /// complete active inventory at register/re-register time.
        #[serde(default, skip_serializing_if = "is_false")]
        pub job_state_reconciliation: bool = false;
    }
    CodingAgentRuns => RUNNER_CAPABILITY_CODING_AGENT_RUNS("coding_agent_runs"),
    v2_baseline = false {
        /// Runner-owned ACP coding-agent execution with closed typed Run lifecycle.
        /// Optional and never inferred from shell/MCP.
        #[serde(default, skip_serializing_if = "is_false")]
        pub coding_agent_runs: bool = false;
    }
    /// Runner-owned native Tool Plugin gateway and explicit dynamic reload support.
    /// Missing on older Runners is false and is never inferred from MCP inventory.
    NativeToolPlugins => RUNNER_CAPABILITY_NATIVE_TOOL_PLUGINS("native_tool_plugins"),
    v2_baseline = false {
        /// Runner-owned native Tool Plugin lifecycle and typed Plugin gateway.
        /// Registration carries capability only; provider/tool inventory remains
        /// Runner-owned and is observed through the exact `plugin_tool` gateway.
        #[serde(default, skip_serializing_if = "is_false")]
        pub native_tool_plugins: bool = false;
    }
    /// Additive capability for resource_link in closed MCP gateway ToolResult
    /// responses. Provider inventory alone cannot imply that an old Server
    /// can decode this newly added wire enum variant.
    McpGatewayResourceLinks => RUNNER_CAPABILITY_MCP_GATEWAY_RESOURCE_LINKS("mcp_gateway_resource_links"),
    v2_baseline = false {
        /// Missing on older Runners is false: do not send them the opt-in field.
        #[serde(default, skip_serializing_if = "is_false")]
        pub mcp_gateway_resource_links: bool = false;
    }
    /// Runner-local durable managed SSH resource registry. Missing on older Runners
    /// is false and is never inferred from one-shot or persistent SSH execution.
    ManagedSshResources => RUNNER_CAPABILITY_MANAGED_SSH_RESOURCES("managed_ssh_resources"),
    v2_baseline = false {
        /// Runner-local managed SSH resource list/register/remove lifecycle.
        #[serde(default, skip_serializing_if = "is_false")]
        pub managed_ssh_resources: bool = false;
    }
    /// First-class read/check and fenced activation of the exact Runner process's
    /// startup-bound configuration path. Missing on older Runners is false; Servers
    /// must never fall back to PID/signal emulation for this operation.
    RunnerConfigControl => RUNNER_CAPABILITY_RUNNER_CONFIG_CONTROL("runner_config_control"),
    v2_baseline = false {
        /// First-class bounded config check/reload implemented by this Runner
        /// process. Missing on older Runners is false and is never inferred from OS,
        /// transport, Plugin support, or protocol generation.
        #[serde(default, skip_serializing_if = "is_false")]
        pub runner_config_control: bool = false;
    }
    /// Narrow Runner-owned observation of configured instruction files. Missing on older Runners is false.
    InstructionRuntime => RUNNER_CAPABILITY_INSTRUCTION_RUNTIME("instruction_runtime"),
    v2_baseline = false {
        /// Runner-owned configured instruction snapshot support. Missing on older Runners is false.
        #[serde(default, skip_serializing_if = "is_false")]
        pub instruction_runtime: bool = false;
    }
}

/// Bounded, non-secret status for the Runner's active configuration generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerConfigReloadStatus {
    pub generation: u64,
    pub last_reload_result: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reload_error_code: Option<String>,
    /// Closed, non-secret field atom for a safely classifiable validation error.
    /// Arbitrary config/parser text is never stored here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reload_error_field: Option<String>,
    /// Closed, non-secret reason atom paired with last_reload_error_field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reload_error_reason: Option<String>,
    pub restart_required: bool,
    #[serde(default)]
    pub restart_required_fields: Vec<String>,
}

impl Default for RunnerConfigReloadStatus {
    fn default() -> Self {
        Self {
            generation: 1,
            last_reload_result: "not_attempted".to_string(),
            last_reload_error_code: None,
            last_reload_error_field: None,
            last_reload_error_reason: None,
            restart_required: false,
            restart_required_fields: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunnerConfigAction {
    Check,
    Reload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunnerConfigExecutionState {
    NotStarted,
    Completed,
    OutcomeUnknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunnerConfigErrorCode {
    InvalidRequest,
    ConfigReadFailed,
    ConfigParseFailed,
    ConfigValidationFailed,
    ProviderConfigInvalid,
    PluginReloadFailed,
    PluginReloadBusy,
    ConfigGenerationConflict,
    RunnerUnavailable,
    RunnerReplaced,
    CapabilityUnavailable,
    InvalidRunnerResponse,
    OutcomeUnknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum RunnerConfigErrorField {
    #[serde(rename = "max_concurrent_jobs")]
    MaxConcurrentJobs,
    #[serde(rename = "skills.roots")]
    SkillsRoots,
    #[serde(rename = "instructions.files")]
    InstructionsFiles,
    #[serde(rename = "policy.managed_worktree_root")]
    ManagedWorktreeRoot,
    #[serde(rename = "shell.max_persistent_shells")]
    ShellMaxPersistentShells,
    #[serde(rename = "shell.persistent_shell_idle_timeout_secs")]
    ShellPersistentShellIdleTimeoutSecs,
    #[serde(rename = "acp.max_concurrent_runs")]
    AcpMaxConcurrentRuns,
    #[serde(rename = "acp.permission_timeout_secs")]
    AcpPermissionTimeoutSecs,
    #[serde(rename = "mcp.request_timeout_secs")]
    McpRequestTimeoutSecs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunnerConfigErrorReason {
    OutOfRange,
    InvalidPath,
}

/// Closed Runner config operation. No filesystem path or raw configuration is
/// accepted: the target Runner always uses its startup-bound config path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunnerConfigOperationRequest {
    pub action: RunnerConfigAction,
    #[serde(default)]
    pub expected_generation: Option<u64>,
}

impl RunnerConfigOperationRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        match (self.action, self.expected_generation) {
            (RunnerConfigAction::Check, None) => Ok(()),
            (RunnerConfigAction::Reload, Some(generation)) if generation > 0 => Ok(()),
            (RunnerConfigAction::Check, Some(_)) => {
                Err("check does not accept expected_generation")
            }
            (RunnerConfigAction::Reload, _) => {
                Err("reload requires a positive expected_generation")
            }
        }
    }
}

fn runner_config_restart_required_fields_schema(
    _: &mut schemars::SchemaGenerator,
) -> schemars::Schema {
    schemars::json_schema!({
        "type": "array",
        "maxItems": RUNNER_CONFIG_RESTART_REQUIRED_FIELDS.len(),
        "uniqueItems": true,
        "items": {
            "type": "string",
            "enum": RUNNER_CONFIG_RESTART_REQUIRED_FIELDS,
        }
    })
}

/// Bounded, non-secret result for one exact Runner config operation. Generation
/// is null only when Control cannot truthfully know the current generation after
/// a delivery failure or replacement; successful Runner responses always carry it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunnerConfigOperationResponse {
    /// Exact config operation attempted by the Runner.
    pub action: RunnerConfigAction,
    /// Whether execution was definitely not started, completed, or has an unknown outcome.
    pub execution_state: RunnerConfigExecutionState,
    /// Candidate validity when validation completed; absent when no trustworthy validation exists.
    pub valid: Option<bool>,
    /// Active Runner config generation when known.
    #[schemars(range(min = 1))]
    pub current_generation: Option<u64>,
    /// Closed, non-secret operation failure code.
    pub error_code: Option<RunnerConfigErrorCode>,
    /// Closed config field identifier for safely classifiable validation failures.
    pub error_field: Option<RunnerConfigErrorField>,
    /// Closed reason paired with `error_field`.
    pub error_reason: Option<RunnerConfigErrorReason>,
    /// Whether some accepted candidate fields require process restart to take effect.
    pub restart_required: bool,
    /// Sorted unique startup-only fields whose candidate values require restart.
    #[schemars(schema_with = "runner_config_restart_required_fields_schema")]
    pub restart_required_fields: Vec<String>,
}

impl RunnerConfigOperationResponse {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.current_generation == Some(0) {
            return Err("current_generation must be positive when present");
        }
        if self.restart_required != !self.restart_required_fields.is_empty() {
            return Err("restart_required does not match restart_required_fields");
        }
        let mut previous: Option<&str> = None;
        for field in &self.restart_required_fields {
            if !RUNNER_CONFIG_RESTART_REQUIRED_FIELDS.contains(&field.as_str()) {
                return Err("unknown restart-required field");
            }
            if previous.is_some_and(|previous| previous >= field.as_str()) {
                return Err("restart-required fields must be sorted and unique");
            }
            previous = Some(field);
        }
        match (self.error_field, self.error_reason) {
            (None, None) => {}
            (Some(_), Some(RunnerConfigErrorReason::OutOfRange)) => {}
            (
                Some(RunnerConfigErrorField::SkillsRoots),
                Some(RunnerConfigErrorReason::InvalidPath),
            )
            | (
                Some(RunnerConfigErrorField::InstructionsFiles),
                Some(RunnerConfigErrorReason::InvalidPath),
            ) => {}
            _ => return Err("invalid config error diagnostic"),
        }
        match self.execution_state {
            RunnerConfigExecutionState::Completed => {
                if self.current_generation.is_none() || self.valid.is_none() {
                    return Err("completed config result requires validity and generation");
                }
                if self.valid == Some(true)
                    && (self.error_code.is_some()
                        || self.error_field.is_some()
                        || self.error_reason.is_some())
                {
                    return Err("valid config result cannot contain an error");
                }
            }
            RunnerConfigExecutionState::NotStarted => {
                if self.valid.is_some() || self.restart_required {
                    return Err(
                        "not-started config result cannot claim validation or restart fields",
                    );
                }
            }
            RunnerConfigExecutionState::OutcomeUnknown => {
                if self.valid.is_some() || self.restart_required {
                    return Err("unknown config outcome cannot claim validation or restart fields");
                }
            }
        }
        Ok(())
    }
}

pub const PROJECT_ROOT_FINGERPRINT_PREFIX: &str = "wc_projroot_";
pub const PROJECT_ROOT_IDENTITY_DOMAIN: &str = "webcodex-project-root-identity-v1";

/// Runner-owned Project lineage facts. This is descriptive identity metadata,
/// never an authorization grant or execution-placement instruction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunnerProjectLineage {
    ManagedWorktreeSource {
        source_project_id: String,
        source_root_fingerprint: String,
        base_sha: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerProjectSummary {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub path: String,
    #[serde(default = "default_shell_true")]
    pub allow_patch: bool,
    #[serde(default)]
    pub kind: Option<String>,
    /// Registration provenance reported by the Runner. This is descriptive
    /// registry metadata, not execution authority. Unknown future values are
    /// intentionally preserved at this wire boundary for rolling upgrades.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration_source: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub disabled: bool,
    /// Stable SHA-256 revision of the persisted project registration record TOML content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Opaque stable ID for this exact persisted Project registration. A new
    /// registration must never reuse the ID, even for the same root and name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registration_incarnation: Option<String>,
    /// Domain-separated identity of the currently observed canonical Project
    /// root. Missing means the Runner could not prove a current root identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_fingerprint: Option<String>,
    /// Registered path for a root that passive inventory cannot currently prove,
    /// including intentionally deferred probes and unavailable local directories.
    /// Explicit access must re-observe the exact registration under Runner policy.
    /// After an explicit observation, path may hold the canonical root instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_root_path: Option<String>,
    /// Explicit persisted lineage only. Never inferred from paths, repository
    /// names, Git remotes, registration provenance, or project kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lineage: Option<RunnerProjectLineage>,
    #[serde(default)]
    pub git_branch: Option<String>,
    #[serde(default)]
    pub git_head: Option<String>,
    #[serde(default)]
    pub git_dirty: Option<bool>,
    pub updated_at: i64,
    /// Project-bound shell profile name (`project.shell_profile`). Non-secret:
    /// just a profile name. `None` means the project did not override the
    /// profile, so the Runner falls back to `shell.default_profile`. Carried so
    /// `list_projects` / `runtime_status` can show which profile a project uses
    /// without exposing env values or init_script contents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_profile: Option<String>,
}

/// One bounded page of a complete Runner project snapshot. Pages are strictly
/// ordered starting at zero. `complete=true` is valid only for the final page;
/// the Server publishes the staged snapshot atomically at that point.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellProjectInventoryPage {
    pub generation: String,
    /// Monotonic within one `agent_instance_id`. The Server keeps a high-water
    /// mark so arbitrarily old generations cannot be replayed after bounded
    /// generation metadata has been cleaned up.
    pub snapshot_sequence: u64,
    pub page_index: u32,
    pub total_reported: usize,
    #[serde(default)]
    pub complete: bool,
    #[serde(default)]
    pub projects: Vec<RunnerProjectSummary>,
}

/// Compact, path-free synchronization status projected by a new Server. Its
/// presence is also the rolling-upgrade negotiation signal: an old Server omits
/// the field, so a new Runner never sends page envelopes it cannot decode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellProjectInventoryStatus {
    pub sync_state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_reported: Option<usize>,
    pub total_synced: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync_at: Option<i64>,
    /// The receiving Server can verify a deferred Project root on explicit access.
    #[serde(default, skip_serializing_if = "is_false")]
    pub supports_deferred_roots: bool,
    pub max_summaries_per_page: usize,
    pub max_serialized_bytes_per_page: usize,
}

impl ShellProjectInventoryStatus {
    pub fn pending(total_synced: usize) -> Self {
        Self {
            sync_state: "pending".to_string(),
            generation: None,
            total_reported: None,
            total_synced,
            last_error_code: None,
            last_sync_at: None,
            supports_deferred_roots: true,
            max_summaries_per_page: PROJECT_INVENTORY_PAGE_MAX_SUMMARIES,
            max_serialized_bytes_per_page: PROJECT_INVENTORY_PAGE_MAX_SERIALIZED_BYTES,
        }
    }
}

/// Sanitized summary of one configured shell profile. Exposes ONLY safe
/// metadata: whether an init_script is set (boolean, never the body), the
/// number of env keys (never the values), the resolved program, and the arg
/// count. Used by `ShellProfilesSummary`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellProfileSummaryEntry {
    pub name: String,
    pub has_init_script: bool,
    pub env_keys_count: usize,
    pub program: String,
    pub args_count: usize,
    /// Shell dialect for this profile derived from the resolved program
    /// basename: `sh`, `bash`, or `custom`. Older Runners omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialect: Option<String>,
}

/// Sanitized summary of a Runner's prepared-shell-profile configuration.
/// Reported by the Runner at registration (carried inside `RunnerPolicySummary`)
/// and exposed in `runtime_status` / `list_runners` / `list_projects` so users can
/// see which profiles are configured and which one a project resolves to.
///
/// This summary NEVER includes: init_script bodies, env values, tokens,
/// Authorization headers, full Runner config, the full env snapshot, or stderr
/// tails. `prepared_cache_count` reflects the number of prepared snapshots at
/// the last registration (snapshots are prepared lazily on first use, so this
/// is typically 0 right after Runner start; it is not a live counter).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellProfilesSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_profile: Option<String>,
    pub configured_count: usize,
    pub prepared_cache_count: usize,
    pub profiles: Vec<ShellProfileSummaryEntry>,
    /// Dialect of the default execution path when no explicit `shell` is
    /// selected: `sh`, `bash`, or `custom`. Reported by the runner from its
    /// actual configuration; the server never guesses. Older Runners omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_dialect: Option<String>,
    /// Dialects this exact Runner can resolve from its effective execution
    /// environment for explicit `shell=` selection; configured custom profiles
    /// may additionally report `custom`. Older Runners omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_dialects: Option<Vec<String>>,
}

/// Bounded, non-secret snapshot of the Runner's experimental tool providers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolProvidersStatus {
    pub strategy: String,
    pub claude_code: ClaudeCodeProviderStatus,
    #[serde(default)]
    pub config_reload: RunnerConfigReloadStatus,
}

/// Bounded evidence for the most recent allowlisted external-provider route.
/// This is metadata only: it never carries tool arguments, file contents,
/// project paths, stderr, or raw RPC payloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderCallSummary {
    pub capability: String,
    pub selected_provider: String,
    pub fallback_used: bool,
    pub result: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_state: Option<String>,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaudeCodeProviderStatus {
    pub enabled: bool,
    pub version: Option<String>,
    pub available: bool,
    pub process_state: String,
    pub discovered_tool_names: Vec<String>,
    pub capabilities: BTreeMap<String, String>,
    pub last_error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_call: Option<ProviderCallSummary>,
}

/// Effective filesystem policy reported by the active Runner configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerFileAccessPolicy {
    #[serde(default)]
    pub allow_cwd_anywhere: bool,
    #[serde(default)]
    pub allowed_roots: Vec<PathBuf>,
}

/// Sanitized Runner policy summary. Carried in the registration payload and
/// exposed in `runtime_status` / `list_runners`. Contains ONLY non-secret
/// fields: it never includes the Agent Token, shell env values, init_script
/// contents, or full Runner config contents. `allowed_roots` is intentionally
/// exposed as a path-policy summary. `shell_profiles` carries the sanitized
/// prepared-shell-profile configuration summary (profile names, default
/// profile, counts) so observability can show which profile a project uses;
/// it never carries env values or init_script bodies.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerPolicySummary {
    #[serde(default = "default_shell_true")]
    pub allow_raw_shell: bool,
    #[serde(flatten)]
    pub file_access: RunnerFileAccessPolicy,
    #[serde(default = "default_policy_max_timeout_secs")]
    pub max_timeout_secs: u64,
    #[serde(default = "default_policy_max_output_bytes")]
    pub max_output_bytes: usize,
    /// Sanitized prepared-shell-profile summary. `None` for older Runners that
    /// did not report one. Never carries env values or init_script bodies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_profiles: Option<ShellProfilesSummary>,
    /// Read-only provider state captured when the Runner registers/reconnects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_providers: Option<ToolProvidersStatus>,
    /// Bounded, non-secret inventory of exact Runner-owned MCP provider
    /// instances captured at registration. This is liveness/capability
    /// metadata only; executable paths, argv, environment, PIDs, and stderr
    /// are never projected to the Server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_gateway_providers: Option<Vec<crate::mcp_gateway::McpGatewayProvider>>,
}

impl Default for RunnerPolicySummary {
    fn default() -> Self {
        Self {
            allow_raw_shell: true,
            file_access: RunnerFileAccessPolicy::default(),
            max_timeout_secs: default_policy_max_timeout_secs(),
            max_output_bytes: default_policy_max_output_bytes(),
            shell_profiles: None,
            tool_providers: None,
            mcp_gateway_providers: None,
        }
    }
}

fn default_policy_max_timeout_secs() -> u64 {
    3600
}

fn default_policy_max_output_bytes() -> usize {
    256 * 1024
}

fn deserialize_registration_capabilities<'de, D>(
    deserializer: D,
) -> Result<RunnerCapabilities, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let Some(object) = value.as_object() else {
        return Err(serde::de::Error::custom(
            "registration capabilities must be an object",
        ));
    };
    if !object.contains_key("shell") {
        return Err(serde::de::Error::missing_field("shell"));
    }
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerRegisterRequest {
    pub client_id: String,
    /// Stable per-process identity for the registering Runner. Generated once
    /// by `webcodex-runner` at startup and reused for the whole process
    /// lifetime (including WebSocket reconnects). The server treats this as
    /// the active Runner lease identity: a successful registration with a new
    /// `agent_instance_id` explicitly takes over `client_id`, while the
    /// replaced instance can no longer poll, submit results, or reclaim the
    /// lease. It is not a secret.
    #[serde(rename = "agent_instance_id")]
    pub runner_instance_id: String,
    /// Canonical Runner protocol generation. This is registration identity, not a
    /// capability bit, and is required at every 0.4 registration ingress.
    #[serde(rename = "agent_protocol_generation")]
    pub runner_protocol_generation: RunnerProtocolGenerationNumber,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub hostname: Option<String>,
    /// Complete Runner capability snapshot for this registration. The field is
    /// required, and `shell` must be explicitly present so 0.4 registration never
    /// inherits the pre-0.4 missing-field=true behavior.
    #[serde(deserialize_with = "deserialize_registration_capabilities")]
    pub capabilities: RunnerCapabilities,
    /// Current brokered login-session eligibility. Absent on transient and
    /// older Runners, which retain their existing direct Computer behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_session_availability: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_control_epoch: Option<String>,
    /// Optional bounded planning context declared by the Runner configuration.
    /// This is descriptive metadata only: it never grants authority or proves
    /// current host/service/network state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_context: Option<RunnerHostContext>,
    /// Sanitized Runner policy summary. Older Runners that omit this field
    /// register with `None`; `runtime_status` / `list_runners` then expose
    /// `null` for the policy so older/minimal payloads stay compatible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<RunnerPolicySummary>,
    /// Unix timestamp when the Runner process started. Reported by the runner
    /// itself so `runner_process` observations come from the process, not
    /// from server-side inference. Older Runners omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_started_at: Option<i64>,
    /// Runner build metadata (crate version and optional git commit). Used
    /// for mixed-version diagnostics; never carries paths or environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<RunnerBuildInfo>,
    /// Effective Job execution concurrency configured for this Runner
    /// process. Older Runners omit it, so the Server must preserve `None`
    /// rather than infer a value from capabilities or observed Jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_concurrency_limit: Option<usize>,
    /// Complete active plus bounded recent-terminal inventory for the current
    /// runner process. Required when `job_state_reconciliation` is declared;
    /// absent for older runners.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_inventory: Option<ShellJobInventory>,
    /// Bounded non-secret startup-owned ACP provider inventory. Executable,
    /// argv, environment, credentials, PID, and private ACP session ids are
    /// never projected to the Server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coding_agent_providers: Option<Vec<crate::coding_agent::CodingAgentProvider>>,
    /// Complete active plus bounded recent-terminal CodingAgentRun inventory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coding_agent_inventory: Option<crate::coding_agent::CodingAgentRunInventory>,
}

/// Non-secret runner build identity for mixed-version diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerBuildInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_commit: Option<String>,
    /// Whether the build workspace contained source changes when build metadata
    /// was captured. `None` means exact source alignment is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_dirty: Option<bool>,
    /// Stable build timestamp/epoch string emitted by the build identity pipeline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built_at: Option<String>,
    /// Cargo target triple for this Runner binary. Never a filesystem path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Cargo target architecture for this Runner binary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
}

pub const RUNNER_HOST_CONTEXT_ROLE_MAX_BYTES: usize = 64;
pub const RUNNER_HOST_CONTEXT_TEXT_MAX_BYTES: usize = 512;
pub const RUNNER_HOST_CONTEXT_TOTAL_MAX_BYTES: usize = 1_536;

/// Small, closed planning context attached to one Runner registration.
///
/// These values are human-authored hints for choosing between already-valid
/// execution paths. They are not capabilities, policy, connection state, or
/// authorization. `source = runner_config` is added by model-facing
/// projections rather than accepted from Runner configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunnerHostContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
}

impl RunnerHostContext {
    /// Validate and canonicalize untrusted/configured host guidance. Errors name
    /// only the invalid field and bound; they never echo configured values.
    pub fn normalized(mut self) -> Result<Self, String> {
        self.role = normalize_host_role(self.role)?;
        self.runtime = normalize_host_context_text("runtime", self.runtime)?;
        self.service = normalize_host_context_text("service", self.service)?;
        self.network = normalize_host_context_text("network", self.network)?;
        self.architecture = normalize_host_context_text("architecture", self.architecture)?;

        let fields = [
            self.role.as_deref(),
            self.runtime.as_deref(),
            self.service.as_deref(),
            self.network.as_deref(),
            self.architecture.as_deref(),
        ];
        if fields.iter().all(|value| value.is_none()) {
            return Err("host_context must contain at least one field".to_string());
        }
        let total = fields
            .iter()
            .flatten()
            .map(|value| value.len())
            .sum::<usize>();
        if total > RUNNER_HOST_CONTEXT_TOTAL_MAX_BYTES {
            return Err(format!(
                "host_context content must be at most {RUNNER_HOST_CONTEXT_TOTAL_MAX_BYTES} UTF-8 bytes total"
            ));
        }
        Ok(self)
    }
}

fn normalize_host_role(value: Option<String>) -> Result<Option<String>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty() || value.len() > RUNNER_HOST_CONTEXT_ROLE_MAX_BYTES {
        return Err(format!(
            "host_context.role must be 1..={RUNNER_HOST_CONTEXT_ROLE_MAX_BYTES} UTF-8 bytes"
        ));
    }
    if !value
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
    {
        return Err(
            "host_context.role may only contain lowercase ASCII letters, digits, '_' and '-'"
                .to_string(),
        );
    }
    Ok(Some(value.to_string()))
}

fn normalize_host_context_text(
    field: &str,
    value: Option<String>,
) -> Result<Option<String>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty() || value.len() > RUNNER_HOST_CONTEXT_TEXT_MAX_BYTES {
        return Err(format!(
            "host_context.{field} must be 1..={RUNNER_HOST_CONTEXT_TEXT_MAX_BYTES} UTF-8 bytes"
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(format!(
            "host_context.{field} must not contain control characters"
        ));
    }
    Ok(Some(value.to_string()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerView {
    pub client_id: String,
    /// Active Runner process identity (UUID) for this client. Empty for views
    /// that predate the instance id field. Not a secret.
    #[serde(default, rename = "agent_instance_id")]
    pub runner_instance_id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub hostname: Option<String>,
    pub status: String,
    /// Bounded descriptive planning context from Runner configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_context: Option<RunnerHostContext>,
    pub connected: bool,
    pub last_seen: i64,
    pub capabilities: RunnerCapabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_session_availability: Option<bool>,
    /// Bounded sanitized startup-owned ACP provider inventory. Logical ids are
    /// model-visible planning metadata; executable/argv/env/PID/private ACP ids
    /// never enter this view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coding_agent_providers: Option<Vec<crate::coding_agent::CodingAgentProvider>>,
    pub pending_requests: usize,
    #[serde(default)]
    pub projects: Vec<RunnerProjectSummary>,
    /// Project inventory synchronization health. Missing means this Server
    /// predates paged inventory synchronization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_inventory: Option<ShellProjectInventoryStatus>,
    /// Canonical Runner protocol generation accepted by the Server at registration.
    #[serde(rename = "agent_protocol_generation")]
    pub runner_protocol_generation: RunnerProtocolGenerationNumber,
    /// Transport the Runner is currently connected over: `"polling"`,
    /// `"websocket"`, or `"quic"`. Defaults to `"polling"` for older
    /// Runners/views.
    #[serde(default = "default_transport_polling")]
    pub transport: String,
    /// Sanitized Runner policy summary reported at registration. `None`
    /// (serialized as `null`/omitted) for older Runners that did not report a
    /// policy. Never contains token/env/init_script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<RunnerPolicySummary>,
    /// When this client_id first registered its current Runner instance.
    #[serde(default)]
    pub registered_at: i64,
    /// When the current transport connection was established (register or
    /// reconnect). `0` for views that predate connection lifecycle tracking.
    #[serde(default)]
    pub connected_at: i64,
    /// When the server observed the last transport disconnect for the current
    /// instance, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disconnected_at: Option<i64>,
    /// Runner-reported process start timestamp, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_started_at: Option<i64>,
    /// Runner-reported build identity, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<RunnerBuildInfo>,
    /// Runner-reported effective Job execution concurrency. `None` for
    /// older Runners; the Server never infers this value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_concurrency_limit: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RunnerRegisterResponse {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<RunnerView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Best-effort graceful lifecycle notice for the HTTP polling transport. It is
/// instance-scoped so a delayed shutdown from a replaced process cannot mark a
/// newer Runner instance offline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerOfflineRequest {
    pub client_id: String,
    #[serde(rename = "agent_instance_id")]
    pub runner_instance_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RunnerOfflineResponse {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellRunRequest {
    pub client_id: String,
    #[serde(default)]
    pub cwd: Option<String>,
    pub command: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub login: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdin: Option<String>,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default = "default_wait_timeout_secs")]
    pub wait_timeout_secs: u64,
}

/// Structured native process representation carried end-to-end. This is the
/// execution source of truth for `run_process`; `RunnerRequest.command`
/// stays empty and is never populated by quoting or JSON-encoding this value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellProcessArgv {
    pub executable: String,
    #[serde(default)]
    pub args: Vec<String>,
}

/// Explicit script language selected by the model-facing `run_script`
/// contract. The Runner owns the mapping from this semantic language to a
/// concrete interpreter; no executable path or custom shell grammar is
/// accepted from the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ShellScriptLanguage {
    Sh,
    Bash,
    Powershell,
    Python,
    Javascript,
    Typescript,
}

impl ShellScriptLanguage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sh => "sh",
            Self::Bash => "bash",
            Self::Powershell => "powershell",
            Self::Python => "python",
            Self::Javascript => "javascript",
            Self::Typescript => "typescript",
        }
    }

    pub fn file_extension(self) -> &'static str {
        match self {
            Self::Sh | Self::Bash => ".sh",
            Self::Powershell => ".ps1",
            Self::Python => ".py",
            Self::Javascript => ".mjs",
            Self::Typescript => ".mts",
        }
    }
}

/// Structured script representation carried end-to-end. This is the
/// execution source of truth for `run_script`;
/// `RunnerRequest.command` stays empty and is never populated by
/// quoting or JSON-encoding this value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellScriptPayload {
    pub language: ShellScriptLanguage,
    pub script: String,
    #[serde(default)]
    pub args: Vec<String>,
}

/// Conservative cross-platform process-input limits.
///
/// Windows ultimately represents argv in a CreateProcess command line even
/// when callers use `Command::args`. Limiting the raw UTF-8 executable + args
/// plus one boundary byte per value to 16,000 bytes leaves room below the
/// 32,767 UTF-16-unit platform ceiling even when quoting doubles every byte.
/// The limit still permits a structured invocation larger than the legacy
/// 8,000-byte shell-command channel. Long scripts/text belong to `run_script`.
pub const PROCESS_EXECUTABLE_MAX_BYTES: usize = 1_024;
pub const PROCESS_ARG_MAX_COUNT: usize = 256;
pub const PROCESS_ARG_MAX_BYTES: usize = 8_192;
pub const PROCESS_ARGV_MAX_BYTES: usize = 16_000;
pub const PROCESS_STDIN_MAX_BYTES: usize = 64 * 1_024;
pub const PROCESS_CWD_MAX_BYTES: usize = 1_024;
pub const DETACHED_IDEMPOTENCY_KEY_MAX_BYTES: usize = 128;
pub const STRUCTURED_EXECUTION_TIMEOUT_MIN_SECS: u64 = 1;
pub const STRUCTURED_EXECUTION_TIMEOUT_MAX_SECS: u64 = 3_600;
pub const STRUCTURED_EXECUTION_TIMEOUT_DEFAULT_SECS: u64 = 60;
/// Raw asynchronous shell Jobs keep the existing one-day admission ceiling.
/// This is independent from the shorter sync-first shell tool ceiling.
pub const RAW_SHELL_JOB_TIMEOUT_DEFAULT_SECS: u64 = 3_600;
pub const RAW_SHELL_JOB_TIMEOUT_MAX_SECS: u64 = 24 * 60 * 60;
/// Ceiling for direct synchronous structured Runner requests.
/// Durable typed Jobs use their execution-form lifetime ceiling instead.
pub const STRUCTURED_EXECUTION_DIRECT_SYNC_TIMEOUT_MAX_SECS: u64 = 120;
pub const PROCESS_TIMEOUT_MAX_SECS: u64 = 7 * 24 * 60 * 60;

pub const SCRIPT_MIN_BYTES: usize = 1;
pub const SCRIPT_MAX_BYTES: usize = 512 * 1024;
pub const SCRIPT_ARG_MAX_COUNT: usize = 256;
pub const SCRIPT_ARG_MAX_BYTES: usize = 8_192;
pub const SCRIPT_ARGV_MAX_BYTES: usize = 16_000;
pub const SCRIPT_STDIN_MAX_BYTES: usize = 64 * 1024;
pub const SCRIPT_CWD_MAX_BYTES: usize = 1_024;
pub const SCRIPT_TIMEOUT_MAX_SECS: u64 = 7 * 24 * 60 * 60;

/// Canonical maximum execution lifetime for a durable Job kind. Shell includes
/// raw asynchronous Jobs, whose admission ceiling is longer than sync-first shell.
/// Unknown, validation, and Skill kinds retain the shared 1-hour ceiling.
pub fn job_execution_timeout_max_secs(kind: &str) -> u64 {
    match kind {
        "project_format" => crate::project_format::PROJECT_FORMAT_TIMEOUT_MAX_SECS,
        "project_build" | "run_process" | "run_detached_process" => PROCESS_TIMEOUT_MAX_SECS,
        "run_script" => SCRIPT_TIMEOUT_MAX_SECS,
        "shell" => RAW_SHELL_JOB_TIMEOUT_MAX_SECS,
        _ => STRUCTURED_EXECUTION_TIMEOUT_MAX_SECS,
    }
}

/// Validate the transport-neutral executable/argv payload. Both Server and
/// Runner call this so a stale or malicious peer cannot bypass either side.
pub fn validate_process_argv(process: &ShellProcessArgv) -> Result<(), String> {
    if process.executable.trim().is_empty() {
        return Err("executable must not be empty".to_string());
    }
    if process.executable.len() > PROCESS_EXECUTABLE_MAX_BYTES {
        return Err(format!(
            "executable is too long; maximum is {PROCESS_EXECUTABLE_MAX_BYTES} bytes"
        ));
    }
    if process.executable.contains('\0') {
        return Err("executable cannot contain NUL bytes".to_string());
    }
    if process.args.len() > PROCESS_ARG_MAX_COUNT {
        return Err(format!(
            "args may contain at most {PROCESS_ARG_MAX_COUNT} entries"
        ));
    }
    let mut total = process.executable.len();
    for (index, arg) in process.args.iter().enumerate() {
        if arg.len() > PROCESS_ARG_MAX_BYTES {
            return Err(format!(
                "args[{index}] is too long; maximum is {PROCESS_ARG_MAX_BYTES} bytes"
            ));
        }
        if arg.contains('\0') {
            return Err(format!("args[{index}] cannot contain NUL bytes"));
        }
        total = total.saturating_add(1).saturating_add(arg.len());
    }
    if total > PROCESS_ARGV_MAX_BYTES {
        return Err(format!(
            "executable and args are too large; maximum total is {PROCESS_ARGV_MAX_BYTES} bytes"
        ));
    }
    if process_uses_shell_command_mode(process) {
        return Err(
            "run_process does not accept shell command modes; use run_shell for shell grammar/short chains or run_script for program-like scripts"
                .to_string(),
        );
    }
    Ok(())
}

/// Validate the complete transport-neutral script request. Both Server and
/// Runner call this exact helper so bounds and rejection ordering cannot drift.
/// Whitespace-only scripts are valid; only a zero-byte script is rejected.
pub fn validate_script_request(
    payload: &ShellScriptPayload,
    stdin: Option<&str>,
    cwd: Option<&str>,
    timeout_secs: u64,
) -> Result<(), String> {
    if payload.script.len() < SCRIPT_MIN_BYTES {
        return Err("script must contain at least 1 UTF-8 byte".to_string());
    }
    if payload.script.len() > SCRIPT_MAX_BYTES {
        return Err(format!(
            "script is too large; maximum is {SCRIPT_MAX_BYTES} bytes"
        ));
    }
    if payload.script.contains('\0') {
        return Err("script cannot contain NUL bytes".to_string());
    }
    if payload.args.len() > SCRIPT_ARG_MAX_COUNT {
        return Err(format!(
            "args may contain at most {SCRIPT_ARG_MAX_COUNT} entries"
        ));
    }
    let mut total = 0usize;
    for (index, arg) in payload.args.iter().enumerate() {
        if arg.len() > SCRIPT_ARG_MAX_BYTES {
            return Err(format!(
                "args[{index}] is too long; maximum is {SCRIPT_ARG_MAX_BYTES} bytes"
            ));
        }
        if arg.contains('\0') {
            return Err(format!("args[{index}] cannot contain NUL bytes"));
        }
        total = total.saturating_add(1).saturating_add(arg.len());
    }
    if total > SCRIPT_ARGV_MAX_BYTES {
        return Err(format!(
            "script args are too large; maximum total is {SCRIPT_ARGV_MAX_BYTES} bytes"
        ));
    }
    if let Some(stdin) = stdin {
        if stdin.len() > SCRIPT_STDIN_MAX_BYTES {
            return Err(format!(
                "stdin is too large; maximum is {SCRIPT_STDIN_MAX_BYTES} bytes"
            ));
        }
        if stdin.contains('\0') {
            return Err("stdin cannot contain NUL bytes".to_string());
        }
    }
    if let Some(cwd) = cwd {
        if cwd.len() > SCRIPT_CWD_MAX_BYTES {
            return Err(format!(
                "cwd is too long; maximum is {SCRIPT_CWD_MAX_BYTES} bytes"
            ));
        }
        if cwd.contains('\0') {
            return Err("cwd cannot contain NUL bytes".to_string());
        }
    }
    if timeout_secs == 0 || timeout_secs > SCRIPT_TIMEOUT_MAX_SECS {
        return Err(format!(
            "timeout_secs must be between 1 and {SCRIPT_TIMEOUT_MAX_SECS}"
        ));
    }
    Ok(())
}

/// Reject the shell-parser forms that would turn `run_process` back into a
/// shell-text transport. Batch files remain a Runner-managed Windows launch
/// mode and do not pass model-authored `/C` text through this check.
pub fn process_uses_shell_command_mode(process: &ShellProcessArgv) -> bool {
    let basename = process
        .executable
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(process.executable.as_str())
        .to_ascii_lowercase();
    match basename.as_str() {
        "sh" | "sh.exe" | "bash" | "bash.exe" => process
            .args
            .iter()
            .take_while(|arg| *arg != "--")
            .any(|arg| {
                let lower = arg.to_ascii_lowercase();
                lower == "-c"
                    || (lower.starts_with('-')
                        && !lower.starts_with("--")
                        && lower[1..].contains('c'))
            }),
        "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe" => process
            .args
            .iter()
            .any(|arg| matches!(arg.to_ascii_lowercase().as_str(), "-command" | "-c")),
        "cmd" | "cmd.exe" => process
            .args
            .iter()
            .any(|arg| arg.eq_ignore_ascii_case("/c")),
        _ => false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellRunResponse {
    pub success: bool,
    pub request_id: String,
    pub client_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub command_preview: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub stdout_truncated: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub stderr_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Server-owned dispatch evidence for synchronous requests. `Some(false)`
    /// proves the request never left the queue; `Some(true)` does not by
    /// itself prove that a command process was spawned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_dispatched: Option<bool>,
    /// Runner-owned command lifecycle evidence. Absent for non-command
    /// requests and legacy Runner results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_execution_state: Option<ShellCommandExecutionState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerPollRequest {
    pub client_id: String,
    /// Active Runner process identity. Must match the instance that currently
    /// holds the lease for `client_id`; a stale/replaced instance is rejected.
    #[serde(rename = "agent_instance_id")]
    pub runner_instance_id: String,
}

/// Polling transport wrapper. Current Runners may attach changed-only sanitized
/// runtime metadata and one bounded project-inventory page.
/// Applied scheduler capacity, fenced by the process-local config generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerJobCapacity {
    pub generation: u64,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerPollPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_access: Option<RunnerFileAccessPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_capacity: Option<RunnerJobCapacity>,
    #[serde(flatten)]
    pub request: RunnerPollRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_providers: Option<ToolProvidersStatus>,
    /// Optional changed-only bounded MCP provider inventory. `None` means no
    /// metadata update; `Some([])` explicitly clears the active inventory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_gateway_providers: Option<Vec<crate::mcp_gateway::McpGatewayProvider>>,
    /// Changed-only login-session eligibility for a brokered persistent Runner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_session_availability: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_control_epoch: Option<String>,
    /// Optional bounded project inventory page for the canonical paged inventory protocol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_inventory_page: Option<ShellProjectInventoryPage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_control_epoch: Option<String>,
    pub request_id: String,
    pub client_id: String,
    #[serde(default = "default_runner_request_kind")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<usize>,
    #[serde(default)]
    pub create_dirs: bool,
    pub command: String,
    /// Optional semantic local-shell selector for raw shell execution. Present
    /// only for `kind = "run_shell"` or `kind = "start_job"`. Older Runners
    /// ignore it, so current Servers send it only after explicit capability
    /// admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<crate::workflow_session_contract::ExecutionShell>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub login: bool,
    /// Typed native process payload. Present only for `kind = "run_process"`
    /// or `kind = "start_process_job"`; defaults to `None` for backward
    /// compatibility with older envelopes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<ShellProcessArgv>,
    /// Typed bounded script payload. Present for `kind = "run_script"`,
    /// `kind = "start_script_job"`, or the server-generated
    /// `kind = "run_internal_posix_script"`; defaults to `None` for backward
    /// compatibility with older envelopes. The raw body never enters `command`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<ShellScriptPayload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdin: Option<String>,
    pub timeout_secs: u64,
    pub requested_by: String,
    pub created_at: i64,
    /// Typed validation bridge payload. Present only for `kind = "validation"`.
    /// Defaults to `None` so older request bodies continue to deserialize.
    /// Never carries arbitrary shell commands — only declarative adapter
    /// requests with project-relative paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<crate::validation_bridge::ValidationBridgeRequest>,
    /// Typed read-only LSP navigation payload. Present only for `kind = "lsp"`.
    /// Defaults to `None` so older request bodies continue to deserialize.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lsp: Option<crate::lsp_bridge::RunnerLspPayload>,
    /// Server-derived safe execution metadata. Async jobs retain it for
    /// same-process recovery; Session-bound SSH shell requests use only the
    /// workflow session/resource fields. It never contains raw command text,
    /// stdin, environment, SSH host/configuration, or credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_context: Option<ShellJobContext>,
    /// Explicit persistent-shell lifecycle request. It is independent from
    /// `job_id`/Job state and absent on all legacy request kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persistent_shell: Option<PersistentShellRequest>,
    /// Closed, typed Runner-owned MCP gateway operation. This is deliberately
    /// separate from shell/file fields and never carries arbitrary JSON-RPC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_gateway: Option<crate::mcp_gateway::McpGatewayRequest>,
    /// Closed typed Runner-owned native Plugin operation. It is deliberately
    /// distinct from MCP, shell fields, and arbitrary JSON-RPC transport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_gateway: Option<crate::plugin::PluginGatewayRequest>,
    /// Closed typed ACP CodingAgentRun operation. Raw ACP JSON-RPC stays local
    /// to the Runner and is never accepted through this transport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coding_agent: Option<crate::coding_agent::CodingAgentRequest>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RunnerPollResponse {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<RunnerRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Current inventory status/acknowledgement. Missing on old Servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_inventory: Option<ShellProjectInventoryStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerResultRequest {
    pub client_id: String,
    /// Active Runner process identity. Must match the instance that currently
    /// holds the lease for `client_id`; a stale/replaced instance is rejected.
    #[serde(rename = "agent_instance_id")]
    pub runner_instance_id: String,
    pub request_id: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub stdout: Option<String>,
    #[serde(default)]
    pub stderr: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub stdout_truncated: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub stderr_truncated: bool,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Narrow Runner-owned lifecycle evidence for one synchronous shell command.
/// This is transport metadata, not a general execution framework: the Runner
/// sets it from its actual process-spawn/collection path, while non-command
/// request results omit it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ShellCommandExecutionState {
    NotStarted,
    OutcomeUnknown,
    TimedOut,
    Completed,
}

/// Transport payload for synchronous Runner results. Flattening preserves the
/// existing HTTP/WebSocket/QUIC JSON shape and adds only optional shell-command
/// lifecycle evidence.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerResultPayload {
    #[serde(flatten)]
    pub result: RunnerResultRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_execution_state: Option<ShellCommandExecutionState>,
    /// Typed MCP gateway result. Present only for a request whose
    /// `mcp_gateway` field was present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_gateway: Option<crate::mcp_gateway::McpGatewayResponse>,
    /// Typed native Plugin gateway result. Present only for a request whose
    /// `plugin_gateway` field was present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_gateway: Option<crate::plugin::PluginGatewayResponse>,
    /// Typed CodingAgentRun result. Present only for a request whose
    /// `coding_agent` field was present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coding_agent: Option<crate::coding_agent::CodingAgentResponse>,
}

impl From<RunnerResultRequest> for RunnerResultPayload {
    fn from(result: RunnerResultRequest) -> Self {
        Self {
            result,
            command_execution_state: None,
            mcp_gateway: None,
            plugin_gateway: None,
            coding_agent: None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RunnerResultResponse {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Server-to-Runner request for one explicit persistent-shell lifecycle
/// operation. The Runner revalidates the project, policy, cwd, and profile on
/// every request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistentShellRequest {
    pub action: String,
    pub shell_id: String,
    pub workflow_session_id: String,
    pub runtime_project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
}

/// Runner-authoritative result for a persistent-shell lifecycle operation.
/// Output is bounded on the Runner before this value crosses the protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistentShellResult {
    pub shell_id: String,
    pub workflow_session_id: String,
    pub runtime_project_id: String,
    pub shell_state: String,
    pub execution_state: String,
    pub command_started: bool,
    pub command_completed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub stdout: String,
    #[serde(default)]
    pub stderr: String,
    #[serde(default)]
    pub stdout_truncated: bool,
    #[serde(default)]
    pub stderr_truncated: bool,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_at: Option<i64>,
    #[serde(default)]
    pub busy: bool,
    #[serde(default)]
    pub already_closed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerPersistentShellResultRequest {
    pub client_id: String,
    #[serde(rename = "agent_instance_id")]
    pub runner_instance_id: String,
    pub request_id: String,
    pub result: PersistentShellResult,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerPersistentShellResultResponse {
    pub success: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellFileOpRequest {
    pub op: String,
    pub client_id: String,
    pub path: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
    // Retired edit fields remain on the operator-facing request only so the
    // Server can reject old payloads explicitly instead of silently ignoring
    // unknown JSON fields. They are never forwarded to the Runner.
    #[serde(default)]
    pub old_text: Option<String>,
    #[serde(default)]
    pub pattern: Option<String>,
    #[serde(default)]
    pub expected_sha256: Option<String>,
    #[serde(default)]
    pub expected_prefix: Option<String>,
    #[serde(default)]
    pub start_line: Option<usize>,
    #[serde(default)]
    pub end_line: Option<usize>,
    #[serde(default)]
    pub line: Option<usize>,
    #[serde(default)]
    pub create_dirs: bool,
    #[serde(default = "default_wait_timeout_secs")]
    pub wait_timeout_secs: u64,
}

#[cfg(test)]
mod envelope_tests {
    use super::*;

    #[test]
    fn project_lineage_wire_kind_is_closed_and_explicit() {
        let lineage = RunnerProjectLineage::ManagedWorktreeSource {
            source_project_id: "source".to_string(),
            source_root_fingerprint: format!("wc_projroot_{}", "1".repeat(64)),
            base_sha: "a".repeat(40),
        };
        let encoded = serde_json::to_value(&lineage).unwrap();
        assert_eq!(encoded["kind"], "managed_worktree_source");
        assert_eq!(encoded["source_project_id"], "source");
        assert!(
            serde_json::from_value::<RunnerProjectLineage>(serde_json::json!({
                "kind": "git_remote_guess",
                "source_project_id": "source",
                "source_root_fingerprint": format!("wc_projroot_{}", "1".repeat(64)),
                "base_sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            }))
            .is_err()
        );
    }

    #[test]
    fn runner_config_operation_contract_is_closed_bounded_and_fail_closed_by_default() {
        assert!(!RunnerCapabilities::default().runner_config_control);

        let check = RunnerConfigOperationRequest {
            action: RunnerConfigAction::Check,
            expected_generation: None,
        };
        assert!(check.validate().is_ok());
        assert!(RunnerConfigOperationRequest {
            action: RunnerConfigAction::Check,
            expected_generation: Some(1),
        }
        .validate()
        .is_err());
        assert!(RunnerConfigOperationRequest {
            action: RunnerConfigAction::Reload,
            expected_generation: None,
        }
        .validate()
        .is_err());
        assert!(RunnerConfigOperationRequest {
            action: RunnerConfigAction::Reload,
            expected_generation: Some(0),
        }
        .validate()
        .is_err());
        assert!(RunnerConfigOperationRequest {
            action: RunnerConfigAction::Reload,
            expected_generation: Some(1),
        }
        .validate()
        .is_ok());

        assert!(
            serde_json::from_value::<RunnerConfigOperationRequest>(serde_json::json!({
                "action": "check",
                "path": "/tmp/not-authorized"
            }))
            .is_err()
        );

        let valid = RunnerConfigOperationResponse {
            action: RunnerConfigAction::Check,
            execution_state: RunnerConfigExecutionState::Completed,
            valid: Some(true),
            current_generation: Some(1),
            error_code: None,
            error_field: None,
            error_reason: None,
            restart_required: false,
            restart_required_fields: Vec::new(),
        };
        assert!(valid.validate().is_ok());

        let leaked_error = serde_json::json!({
            "action": "check",
            "execution_state": "completed",
            "valid": false,
            "current_generation": 1,
            "error_code": "/private/path?token=secret",
            "error_field": null,
            "error_reason": null,
            "restart_required": false,
            "restart_required_fields": []
        });
        assert!(serde_json::from_value::<RunnerConfigOperationResponse>(leaked_error).is_err());

        let skills_path = RunnerConfigOperationResponse {
            action: RunnerConfigAction::Check,
            execution_state: RunnerConfigExecutionState::Completed,
            valid: Some(false),
            current_generation: Some(1),
            error_code: Some(RunnerConfigErrorCode::ConfigValidationFailed),
            error_field: Some(RunnerConfigErrorField::SkillsRoots),
            error_reason: Some(RunnerConfigErrorReason::InvalidPath),
            restart_required: false,
            restart_required_fields: Vec::new(),
        };
        assert!(skills_path.validate().is_ok());

        let mut unbounded_field = valid;
        unbounded_field.restart_required = true;
        unbounded_field.restart_required_fields = vec!["arbitrary.path".to_string()];
        assert!(unbounded_field.validate().is_err());
    }

    fn sample_process_request() -> RunnerRequest {
        RunnerRequest {
            computer_control_epoch: None,
            login: false,
            request_id: "req-process-1".to_string(),
            client_id: "ws-1".to_string(),
            kind: "run_process".to_string(),
            job_id: None,
            cwd: Some("sub dir".to_string()),
            path: None,
            content: None,
            max_bytes: None,
            expected_sha256: None,
            expected_prefix: None,
            start_line: None,
            end_line: None,
            create_dirs: false,
            command: String::new(),
            shell: None,
            process: Some(ShellProcessArgv {
                executable: "argv-helper".to_string(),
                args: vec![
                    "literal space".to_string(),
                    "\"quote\"".to_string(),
                    "$(not-shell)".to_string(),
                ],
            }),
            script: None,
            stdin: Some("bounded input".to_string()),
            timeout_secs: 60,
            requested_by: "tester".to_string(),
            created_at: 123,
            validation: None,
            lsp: None,
            job_context: None,
            mcp_gateway: None,
            plugin_gateway: None,
            coding_agent: None,
            persistent_shell: None,
        }
    }

    fn sample_process_job_request() -> RunnerRequest {
        let mut request = sample_process_request();
        request.kind = "start_process_job".to_string();
        request.job_id = Some("job-process-1".to_string());
        request.job_context = Some(ShellJobContext {
            runtime_project_id: None,
            workflow_session_id: None,
            ssh_resource: None,
            project_cwd: Some("sub dir".to_string()),
            cwd: Some("sub dir".to_string()),
            purpose: Some("test".to_string()),
            shell: Some("direct_argv".to_string()),
            command_preview: "argv-helper literal space …".to_string(),
            validation_steps: Vec::new(),
            validation: None,
            structured_execution: Some(ShellJobStructuredExecutionMetadata {
                execution_source: "run_process".to_string(),
                language: None,
                script_bytes: None,
                arg_count: 3,
                stdin_present: true,
                validation_identity: None,
                validation_tool: None,
                assertion_name: None,
            }),
        });
        request
    }

    fn sample_script_request() -> RunnerRequest {
        RunnerRequest {
            computer_control_epoch: None,
            login: false,
            request_id: "req-script-1".to_string(),
            client_id: "ws-1".to_string(),
            kind: "run_script".to_string(),
            job_id: None,
            cwd: Some("sub dir".to_string()),
            path: None,
            content: None,
            max_bytes: None,
            expected_sha256: None,
            expected_prefix: None,
            start_line: None,
            end_line: None,
            create_dirs: false,
            command: String::new(),
            shell: None,
            process: None,
            script: Some(ShellScriptPayload {
                language: ShellScriptLanguage::Bash,
                script: "printf '%s\\n' \"$1\"".to_string(),
                args: vec!["two words".to_string(), "$(literal)".to_string()],
            }),
            stdin: Some("bounded input".to_string()),
            timeout_secs: 60,
            requested_by: "tester".to_string(),
            created_at: 123,
            validation: None,
            lsp: None,
            job_context: None,
            mcp_gateway: None,
            plugin_gateway: None,
            coding_agent: None,
            persistent_shell: None,
        }
    }

    fn sample_script_job_request() -> RunnerRequest {
        let mut request = sample_script_request();
        request.kind = "start_script_job".to_string();
        request.job_id = Some("job-script-1".to_string());
        request.job_context = Some(ShellJobContext {
            runtime_project_id: None,
            workflow_session_id: None,
            ssh_resource: None,
            project_cwd: Some("sub dir".to_string()),
            cwd: Some("sub dir".to_string()),
            purpose: Some("test".to_string()),
            shell: Some("bash".to_string()),
            command_preview: "bash script (18 bytes, 2 args)".to_string(),
            validation_steps: Vec::new(),
            validation: None,
            structured_execution: Some(ShellJobStructuredExecutionMetadata {
                execution_source: "run_script".to_string(),
                language: Some(ShellScriptLanguage::Bash),
                script_bytes: Some(18),
                arg_count: 2,
                stdin_present: true,
                validation_identity: None,
                validation_tool: None,
                assertion_name: None,
            }),
        });
        request
    }

    #[test]
    fn runner_host_context_is_closed_normalized_and_bounded() {
        let context = RunnerHostContext {
            role: Some(" server_host ".to_string()),
            runtime: Some(" Prefer the local Runner for host operations. ".to_string()),
            service: None,
            network: None,
            architecture: None,
        }
        .normalized()
        .unwrap();
        assert_eq!(context.role.as_deref(), Some("server_host"));
        assert_eq!(
            context.runtime.as_deref(),
            Some("Prefer the local Runner for host operations.")
        );

        let unknown = serde_json::from_value::<RunnerHostContext>(serde_json::json!({
            "role": "server_host",
            "arbitrary": "not an extension point"
        }));
        assert!(unknown.is_err());
        assert!(RunnerHostContext {
            role: Some("Server Host".to_string()),
            ..Default::default()
        }
        .normalized()
        .unwrap_err()
        .contains("host_context.role"));
        assert!(RunnerHostContext {
            runtime: Some("x".repeat(RUNNER_HOST_CONTEXT_TEXT_MAX_BYTES + 1)),
            ..Default::default()
        }
        .normalized()
        .unwrap_err()
        .contains("host_context.runtime"));
        assert!(RunnerHostContext::default()
            .normalized()
            .unwrap_err()
            .contains("at least one field"));
    }

    fn sample_register() -> RunnerRegisterRequest {
        RunnerRegisterRequest {
            computer_session_availability: None,
            computer_control_epoch: None,
            process_started_at: None,
            build: None,
            client_id: "ws-1".to_string(),
            runner_instance_id: "11111111-1111-1111-1111-111111111111".to_string(),
            runner_protocol_generation: RUNNER_PROTOCOL_GENERATION_V2,
            display_name: Some("WS Agent".to_string()),
            owner: Some("alice".to_string()),
            hostname: None,
            host_context: None,
            capabilities: RunnerCapabilities {
                shell: true,
                explicit_shell_selection: false,
                bash_login_shell: false,
                file_read: true,
                file_write: false,
                file_list_page: false,
                artifact_export_chunk_read: false,
                artifact_export_streaming_metadata: false,
                structured_file_delete: false,
                apply_text_edit_occurrence: false,
                apply_text_edit_local_guard_without_sha: false,
                apply_text_edit_line_scope: false,
                apply_text_edit_range: false,
                apply_file_write: false,
                apply_text_edit_expected_match_count: false,
                apply_patch: false,
                apply_patch_match_metadata: false,
                apply_patch_matching_mode: false,
                git: false,
                jobs: true,
                async_jobs: true,
                async_shell_jobs: true,
                ssh_shell: true,
                persistent_shell: true,
                ssh_persistent_shell: true,
                structured_validation_argv: true,
                structured_cargo_test_count_assertion: true,
                structured_cargo_test_execution_policy: true,
                structured_cargo_test_lib: true,
                structured_cargo_check_packages: true,
                structured_go_test_json: true,
                project_validation_v1: false,
                project_build_v1: false,
                project_build_rust_options_v1: false,
                project_build_node_v1: false,
                project_validation_node_json_v1: false,
                project_build_python_v1: false,
                project_format_v1: false,
                project_format_go_v1: false,
                project_dependency_policy_v1: false,
                project_dependency_resolution_offline_v1: false,
                project_go_single_module_v1: false,
                project_validation_package_scope_v1: false,
                project_all_packages_v1: false,
                project_workspace_exclusions_v1: false,
                project_validation_test_options_v1: false,
                project_validation_python_pytest_v1: false,
                project_validation_python_ruff_v1: false,
                project_validation_node_script_check_v1: false,
                project_validation_node_tap_v1: false,
                project_validation_rust_clippy_v1: false,
                project_validation_rust_clippy_offline_v1: false,
                structured_go_test_tool: true,
                structured_go_test_packages: true,
                structured_process_argv: true,
                structured_script_payload: true,
                structured_script_javascript: true,
                structured_script_typescript: true,
                structured_script_python: true,
                internal_posix_script: true,
                structured_execution_jobs: true,
                job_process_input: true,
                detached_process_jobs: true,
                lsp_read_only_navigation: false,
                lsp_call_hierarchy: false,
                project_lifecycle: false,
                project_settings_update: false,
                project_path_registration: false,
                managed_worktree: false,
                skill_runtime: false,
                skill_resource_metadata: false,
                skill_resource_execution: false,
                skill_management: false,
                browser_observe: false,
                browser_control: false,
                browser_element_action_admission: false,
                browser_batch: false,
                browser_semantic_query: false,
                browser_complex_controls: false,
                browser_launch: false,
                browser_extension_bridge: false,
                browser_managed_profile: false,
                browser_surface_handoff: false,
                browser_user_handoff: false,
                computer_observe: false,
                computer_application_discovery: false,
                computer_application_launch: false,
                computer_display_observe: false,
                computer_pointer_control: false,
                computer_clipboard_read: false,
                computer_clipboard_write: false,
                computer_snapshot_region: false,
                computer_accessibility_observe: false,
                computer_element_state: false,
                computer_control: false,
                computer_local_control: false,
                computer_scroll_to_element: false,
                computer_key_input: false,
                computer_selection: false,
                computer_scroll: false,
                computer_letter_shortcuts: false,
                computer_key_chords: false,
                computer_window_activate: false,
                computer_minimized_windows: false,
                computer_text_input: false,
                job_state_reconciliation: false,
                coding_agent_runs: false,
                native_tool_plugins: false,
                mcp_gateway_resource_links: false,
                managed_ssh_resources: false,
                runner_config_control: false,
                instruction_runtime: false,
            },
            policy: None,
            job_concurrency_limit: Some(4),
            job_inventory: None,
            coding_agent_providers: None,
            coding_agent_inventory: None,
        }
    }

    fn sample_tool_providers() -> ToolProvidersStatus {
        ToolProvidersStatus {
            strategy: "claude_code_then_native".to_string(),
            claude_code: ClaudeCodeProviderStatus {
                enabled: true,
                version: Some("2.1.217".to_string()),
                available: true,
                process_state: "running".to_string(),
                discovered_tool_names: vec!["Edit".to_string()],
                capabilities: BTreeMap::from([
                    ("edit_file".to_string(), "available".to_string()),
                    ("search_project_text".to_string(), "unmapped".to_string()),
                ]),
                last_error_code: None,
                last_call: None,
            },
            config_reload: RunnerConfigReloadStatus::default(),
        }
    }

    #[test]
    fn register_envelope_round_trips_with_type_tag() {
        let env = RunnerEnvelope::Register {
            payload: sample_register(),
        };
        let json = env.to_json().unwrap();
        assert!(json.contains(r#""type":"register""#), "json was: {json}");
        assert!(json.contains(r#""client_id":"ws-1""#));
        assert!(!json.contains(r#""auth_token""#), "json was: {json}");
        let back = RunnerEnvelope::from_slice(json.as_bytes()).unwrap();
        match back {
            RunnerEnvelope::Register { payload, .. } => {
                assert_eq!(payload.client_id, "ws-1");
                assert_eq!(payload.job_concurrency_limit, Some(4));
                assert_eq!(
                    payload.runner_protocol_generation,
                    RUNNER_PROTOCOL_GENERATION_V2
                );
                let caps = payload.capabilities;
                assert!(caps.shell);
                assert!(!caps.file_write);
                assert!(caps.persistent_shell);
            }
            other => panic!("expected register, got {:?}", other.kind()),
        }
    }

    #[test]
    fn raw_protocol_generation_number_preserves_future_wire_values_for_ingress_rejection() {
        let mut payload = sample_register();
        payload.runner_protocol_generation = RunnerProtocolGenerationNumber::new(u16::MAX);
        let json = serde_json::to_string(&payload).unwrap();
        let decoded: RunnerRegisterRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.runner_protocol_generation.get(), u16::MAX);
    }

    #[test]
    fn legacy_capabilities_default_persistent_shell_to_false() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"shell":true,"jobs":true}"#).unwrap();
        assert!(capabilities.shell);
        assert!(capabilities.jobs);
        assert!(!capabilities.persistent_shell);
        // SSH persistent shells are never implied by ssh_shell or persistent_shell;
        // a legacy/older runner that omits the field fails closed.
        assert!(!capabilities.ssh_shell);
        assert!(!capabilities.ssh_persistent_shell);
        assert!(!capabilities.structured_execution_jobs);
        assert!(!capabilities.project_path_registration);
        assert!(!capabilities.structured_file_delete);
        assert!(!capabilities.artifact_export_streaming_metadata);
        assert!(!capabilities.computer_observe);
        assert!(!capabilities.computer_application_discovery);
        assert!(!capabilities.computer_application_launch);
        assert!(!capabilities.computer_accessibility_observe);
        assert!(!capabilities.computer_element_state);
        assert!(!capabilities.computer_control);
        assert!(!capabilities.computer_key_input);
        assert!(!capabilities.computer_window_activate);
        assert!(!RunnerCapabilities::default().ssh_persistent_shell);
        assert!(!capabilities.computer_text_input);
        assert!(!RunnerCapabilities::default().project_path_registration);
        assert!(!RunnerCapabilities::default().computer_observe);
        assert!(!RunnerCapabilities::default().computer_application_discovery);
        assert!(!RunnerCapabilities::default().computer_application_launch);
        assert!(!RunnerCapabilities::default().computer_accessibility_observe);
        assert!(!RunnerCapabilities::default().computer_element_state);
        assert!(!RunnerCapabilities::default().computer_control);
        assert!(!RunnerCapabilities::default().computer_key_input);
        assert!(!RunnerCapabilities::default().computer_window_activate);
        assert!(!RunnerCapabilities::default().computer_text_input);
        assert!(!RunnerCapabilities::default().artifact_export_streaming_metadata);
    }

    #[test]
    fn artifact_export_streaming_metadata_capability_deserializes_only_when_present() {
        let missing: RunnerCapabilities =
            serde_json::from_str(r#"{"artifact_export_chunk_read":true}"#).unwrap();
        assert!(missing.artifact_export_chunk_read);
        assert!(!missing.artifact_export_streaming_metadata);
        let present: RunnerCapabilities = serde_json::from_str(
            r#"{"artifact_export_chunk_read":true,"artifact_export_streaming_metadata":true}"#,
        )
        .unwrap();
        assert!(present.artifact_export_streaming_metadata);
    }

    #[test]
    fn mcp_resource_links_are_an_additive_wire_capability() {
        let legacy: RunnerCapabilities = serde_json::from_str(r#"{"shell":true}"#).unwrap();
        assert!(!legacy.mcp_gateway_resource_links);
        assert!(serde_json::to_value(&legacy)
            .unwrap()
            .get("mcp_gateway_resource_links")
            .is_none());
        let enabled: RunnerCapabilities =
            serde_json::from_str(r#"{"mcp_gateway_resource_links":true}"#).unwrap();
        assert!(enabled.supports(RunnerCapabilityId::McpGatewayResourceLinks));
    }

    #[test]
    fn structured_file_delete_capability_deserializes_only_when_present() {
        let missing: RunnerCapabilities = serde_json::from_str(r#"{"shell":true}"#).unwrap();
        assert!(!missing.structured_file_delete);
        let present: RunnerCapabilities =
            serde_json::from_str(r#"{"structured_file_delete":true}"#).unwrap();
        assert!(present.structured_file_delete);
    }

    #[test]
    fn project_path_registration_capability_deserializes_when_present() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"project_path_registration":true}"#).unwrap();
        assert!(capabilities.project_path_registration);
    }

    #[test]
    fn browser_element_action_admission_is_additive_and_default_false() {
        let legacy: RunnerCapabilities = serde_json::from_str(
            r#"{"browser_observe":true,"browser_control":true,"browser_launch":true}"#,
        )
        .unwrap();
        assert!(legacy.browser_observe);
        assert!(legacy.browser_control);
        assert!(!legacy.browser_element_action_admission);
        assert!(!legacy.browser_batch);
        assert!(!legacy.browser_semantic_query);
        assert!(!serde_json::to_value(&legacy)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("browser_semantic_query"));
        let query: RunnerCapabilities =
            serde_json::from_str(r#"{"browser_semantic_query":true}"#).unwrap();
        assert!(query.browser_semantic_query);
        assert!(legacy.browser_launch);

        let present: RunnerCapabilities =
            serde_json::from_str(r#"{"browser_element_action_admission":true}"#).unwrap();
        assert!(present.browser_element_action_admission);
        assert!(!present.browser_observe);
        assert!(!present.browser_control);
        assert!(!present.browser_launch);
        assert!(
            RUNNER_CAPABILITY_NAMES.contains(&RUNNER_CAPABILITY_BROWSER_ELEMENT_ACTION_ADMISSION)
        );
        assert!(!RUNNER_PROTOCOL_GENERATION_V2_BASELINE_CAPABILITY_NAMES
            .contains(&RUNNER_CAPABILITY_BROWSER_ELEMENT_ACTION_ADMISSION));
        let batch: RunnerCapabilities = serde_json::from_str(r#"{"browser_batch":true}"#).unwrap();
        assert!(batch.browser_batch);
        assert!(!batch.browser_control);
        assert!(RUNNER_CAPABILITY_NAMES.contains(&RUNNER_CAPABILITY_BROWSER_BATCH));
        assert!(!RUNNER_PROTOCOL_GENERATION_V2_BASELINE_CAPABILITY_NAMES
            .contains(&RUNNER_CAPABILITY_BROWSER_BATCH));
    }

    #[test]
    fn computer_observe_capability_deserializes_only_when_present() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_observe":true}"#).unwrap();
        assert!(capabilities.computer_observe);
        assert!(!capabilities.file_read);
    }

    #[test]
    fn computer_application_capabilities_are_additive_and_default_false() {
        let legacy: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_observe":true,"computer_control":true}"#).unwrap();
        assert!(legacy.computer_observe);
        assert!(legacy.computer_control);
        assert!(!legacy.computer_application_discovery);
        assert!(!legacy.computer_application_launch);
        assert!(!legacy.computer_display_observe);
        assert!(!legacy.computer_pointer_control);
        assert!(!legacy.computer_clipboard_read);
        assert!(!legacy.computer_clipboard_write);

        let discovery: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_application_discovery":true}"#).unwrap();
        assert!(discovery.computer_application_discovery);
        assert!(!discovery.computer_application_launch);
        assert!(!discovery.computer_observe);
        assert!(!discovery.computer_control);
        assert!(!discovery.computer_display_observe);
        assert!(!discovery.computer_pointer_control);

        let launch: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_application_launch":true}"#).unwrap();
        assert!(launch.computer_application_launch);
        assert!(!launch.computer_application_discovery);
        assert!(!launch.computer_observe);
        assert!(!launch.computer_control);
        assert!(!launch.computer_display_observe);
        assert!(!launch.computer_pointer_control);

        let display: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_display_observe":true}"#).unwrap();
        assert!(display.computer_display_observe);
        assert!(!display.computer_observe);
        assert!(!display.computer_snapshot_region);
        assert!(!display.computer_application_discovery);
        assert!(!display.computer_application_launch);
        assert!(!display.computer_pointer_control);

        let pointer: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_pointer_control":true}"#).unwrap();
        assert!(pointer.computer_pointer_control);
        assert!(!pointer.computer_control);
        assert!(!pointer.computer_display_observe);
        assert!(!pointer.computer_observe);
        assert!(!pointer.computer_clipboard_read);
        assert!(!pointer.computer_clipboard_write);

        let clipboard_read: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_clipboard_read":true}"#).unwrap();
        assert!(clipboard_read.computer_clipboard_read);
        assert!(!clipboard_read.computer_clipboard_write);
        assert!(!clipboard_read.computer_control);
        assert!(!clipboard_read.computer_observe);
        assert!(!clipboard_read.computer_pointer_control);

        let clipboard_write: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_clipboard_write":true}"#).unwrap();
        assert!(clipboard_write.computer_clipboard_write);
        assert!(!clipboard_write.computer_clipboard_read);
        assert!(!clipboard_write.computer_control);
        assert!(!clipboard_write.computer_display_observe);

        assert!(RUNNER_CAPABILITY_NAMES.contains(&RUNNER_CAPABILITY_COMPUTER_APPLICATION_DISCOVERY));
        assert!(RUNNER_CAPABILITY_NAMES.contains(&RUNNER_CAPABILITY_COMPUTER_APPLICATION_LAUNCH));
        assert!(RUNNER_CAPABILITY_NAMES.contains(&RUNNER_CAPABILITY_COMPUTER_DISPLAY_OBSERVE));
        assert!(RUNNER_CAPABILITY_NAMES.contains(&RUNNER_CAPABILITY_COMPUTER_POINTER_CONTROL));
        assert!(RUNNER_CAPABILITY_NAMES.contains(&RUNNER_CAPABILITY_COMPUTER_CLIPBOARD_READ));
        assert!(RUNNER_CAPABILITY_NAMES.contains(&RUNNER_CAPABILITY_COMPUTER_CLIPBOARD_WRITE));
    }

    #[test]
    fn computer_snapshot_region_capability_deserializes_only_when_present() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_observe":true}"#).unwrap();
        assert!(capabilities.computer_observe);
        assert!(!capabilities.computer_snapshot_region);

        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_snapshot_region":true}"#).unwrap();
        assert!(capabilities.computer_snapshot_region);
        assert!(!capabilities.computer_observe);
        assert!(!capabilities.computer_accessibility_observe);
    }

    #[test]
    fn computer_accessibility_observe_capability_deserializes_only_when_present() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_accessibility_observe":true}"#).unwrap();
        assert!(capabilities.computer_accessibility_observe);
        assert!(!capabilities.computer_observe);
    }

    #[test]
    fn computer_element_state_capability_deserializes_only_when_present() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_accessibility_observe":true}"#).unwrap();
        assert!(capabilities.computer_accessibility_observe);
        assert!(!capabilities.computer_element_state);

        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_element_state":true}"#).unwrap();
        assert!(capabilities.computer_element_state);
        assert!(!capabilities.computer_accessibility_observe);
        assert!(!capabilities.computer_control);
    }

    #[test]
    fn computer_control_capability_deserializes_only_when_present() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_control":true}"#).unwrap();
        assert!(capabilities.computer_control);
        assert!(!capabilities.computer_observe);
        assert!(!capabilities.computer_accessibility_observe);
    }

    #[test]
    fn computer_scroll_to_element_capability_is_distinct_from_control() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_control":true}"#).unwrap();
        assert!(capabilities.computer_control);
        assert!(!capabilities.computer_scroll_to_element);

        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_scroll_to_element":true}"#).unwrap();
        assert!(capabilities.computer_scroll_to_element);
        assert!(!capabilities.computer_control);
        assert!(!capabilities.computer_observe);
    }

    #[test]
    fn computer_key_input_capability_is_distinct_from_control() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_control":true}"#).unwrap();
        assert!(capabilities.computer_control);
        assert!(!capabilities.computer_key_input);

        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_key_input":true}"#).unwrap();
        assert!(capabilities.computer_key_input);
        assert!(!capabilities.computer_letter_shortcuts);
        assert!(!capabilities.computer_control);
        assert!(!capabilities.computer_observe);
    }

    #[test]
    fn computer_letter_shortcuts_capability_is_additive() {
        let caps: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_letter_shortcuts":true}"#).unwrap();
        assert!(caps.supports(RunnerCapabilityId::ComputerLetterShortcuts));
        assert!(!caps.computer_key_input);
        assert!(!RunnerCapabilities::default().computer_letter_shortcuts);
        assert_eq!(
            RunnerCapabilityId::from_wire_name("computer_letter_shortcuts"),
            Some(RunnerCapabilityId::ComputerLetterShortcuts)
        );
    }

    #[test]
    fn computer_key_chords_capability_is_not_implied_by_legacy_keys() {
        let legacy: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_key_input":true,"computer_letter_shortcuts":true}"#)
                .unwrap();
        assert!(!legacy.computer_key_chords);
        let chords: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_key_chords":true}"#).unwrap();
        assert!(chords.supports(RunnerCapabilityId::ComputerKeyChords));
        assert!(!chords.computer_key_input);
        assert!(!chords.computer_letter_shortcuts);
        assert!(!RunnerCapabilities::default().computer_key_chords);
        assert_eq!(
            RunnerCapabilityId::from_wire_name("computer_key_chords"),
            Some(RunnerCapabilityId::ComputerKeyChords)
        );
    }

    #[test]
    fn computer_window_activate_capability_deserializes_only_when_present() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_control":true}"#).unwrap();
        assert!(capabilities.computer_control);
        assert!(!capabilities.computer_window_activate);

        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_window_activate":true}"#).unwrap();
        assert!(capabilities.computer_window_activate);
        assert!(!capabilities.computer_control);
        assert!(!capabilities.computer_observe);
    }

    #[test]
    fn computer_text_input_capability_deserializes_only_when_present() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_control":true}"#).unwrap();
        assert!(capabilities.computer_control);
        assert!(!capabilities.computer_text_input);

        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"computer_text_input":true}"#).unwrap();
        assert!(capabilities.computer_text_input);
        assert!(!capabilities.computer_control);
        assert!(!capabilities.computer_accessibility_observe);
    }

    fn reconciliation_inventory() -> ShellJobInventory {
        ShellJobInventory {
            active_complete: true,
            jobs: vec![ShellJobSnapshot {
                job_id: "job-original".to_string(),
                request_id: "request-original".to_string(),
                status: "running".to_string(),
                update_seq: 9,
                created_at: 1_700_000_000,
                started_at: Some(1_700_000_001),
                ended_at: None,
                exit_code: None,
                duration_ms: None,
                error: None,
                command_execution_state: None,
                context: ShellJobContext {
                    runtime_project_id: Some("agent:oe:demo".to_string()),
                    workflow_session_id: Some("wc_sess_reconcile".to_string()),
                    ssh_resource: None,
                    project_cwd: Some("/srv/demo".to_string()),
                    cwd: Some("/srv/demo".to_string()),
                    purpose: Some("test".to_string()),
                    shell: Some("bash".to_string()),
                    command_preview: "cargo test focused".to_string(),
                    validation_steps: Vec::new(),
                    validation: None,
                    structured_execution: None,
                },
                stdout: ShellJobStreamSnapshot {
                    tail: "one\n".to_string(),
                    first_retained_line: 1,
                    next_line: 2,
                    truncated: false,
                },
                stderr: ShellJobStreamSnapshot::default(),
                validation_progress: None,
                test_count_evidence: None,
                format_mutation: None,
                build_artifacts: None,
                activity: None,
            }],
        }
    }

    #[tokio::test]
    async fn job_reconciliation_inventory_round_trips_across_all_register_transports() {
        let inventory = reconciliation_inventory();
        let mut polling = sample_register();
        polling.capabilities.job_state_reconciliation = true;
        polling.job_inventory = Some(inventory.clone());
        let polling_json = serde_json::to_vec(&polling).unwrap();
        let polling_back: RunnerRegisterRequest = serde_json::from_slice(&polling_json).unwrap();
        assert_eq!(polling_back.job_inventory.as_ref(), Some(&inventory));
        assert_eq!(polling_back.job_concurrency_limit, Some(4));

        let websocket = polling.clone();
        let websocket_json = RunnerEnvelope::Register { payload: websocket }
            .to_json()
            .unwrap();
        let websocket_back = RunnerEnvelope::from_slice(websocket_json.as_bytes()).unwrap();
        match websocket_back {
            RunnerEnvelope::Register { payload, .. } => {
                assert_eq!(payload.job_inventory.as_ref(), Some(&inventory));
                assert_eq!(payload.job_concurrency_limit, Some(4));
            }
            other => panic!("expected websocket register, got {:?}", other.kind()),
        }

        let quic = polling;
        let quic_frame = encode_quic_register_frame(&QuicRegisterFrame::new(
            quic,
            Some("test-only-token".to_string()),
        ))
        .unwrap();
        let mut quic_reader = quic_frame.as_slice();
        let (payload, auth_token) = read_quic_register_frame(&mut quic_reader)
            .await
            .unwrap()
            .into_parts();
        assert_eq!(payload.job_inventory.as_ref(), Some(&inventory));
        assert_eq!(payload.job_concurrency_limit, Some(4));
        assert_eq!(auth_token.as_deref(), Some("test-only-token"));
    }

    #[test]
    fn request_envelope_flattens_shell_request_fields() {
        let request = RunnerRequest {
            computer_control_epoch: None,
            login: false,
            request_id: "req-1".to_string(),
            client_id: "ws-1".to_string(),
            kind: "run_shell".to_string(),
            job_id: None,
            cwd: Some("/tmp".to_string()),
            path: None,
            content: None,
            max_bytes: None,
            expected_sha256: None,
            expected_prefix: None,
            start_line: None,
            end_line: None,
            create_dirs: false,
            command: "echo hi".to_string(),
            shell: Some(crate::workflow_session_contract::ExecutionShell::Bash),
            process: None,
            script: None,
            stdin: Some("input".to_string()),
            timeout_secs: 10,
            requested_by: "tester".to_string(),
            created_at: 123,
            validation: None,
            lsp: None,
            job_context: None,
            mcp_gateway: None,
            plugin_gateway: None,
            coding_agent: None,
            persistent_shell: None,
        };
        let env = RunnerEnvelope::Request { request };
        let json = env.to_json().unwrap();
        assert!(json.contains(r#""type":"request""#));
        assert!(json.contains(r#""request_id":"req-1""#));
        assert!(json.contains(r#""kind":"run_shell""#));
        assert!(json.contains(r#""command":"echo hi""#));
        assert!(json.contains(r#""shell":"bash""#));
        assert!(json.contains(r#""stdin":"input""#));
        let back = RunnerEnvelope::from_slice(json.as_bytes()).unwrap();
        match back {
            RunnerEnvelope::Request { request } => {
                assert_eq!(request.request_id, "req-1");
                assert_eq!(request.command, "echo hi");
                assert_eq!(
                    request.shell,
                    Some(crate::workflow_session_contract::ExecutionShell::Bash)
                );
            }
            other => panic!("expected request, got {:?}", other.kind()),
        }
    }

    #[tokio::test]
    async fn structured_process_request_round_trips_polling_websocket_and_quic() {
        let request = sample_process_request();
        let polling: RunnerPollResponse = serde_json::from_value(
            serde_json::to_value(RunnerPollResponse {
                success: true,
                request: Some(request.clone()),
                error: None,
                project_inventory: None,
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(polling.request.as_ref().unwrap().process, request.process);
        assert_eq!(polling.request.as_ref().unwrap().command, "");
        assert_eq!(polling.request.as_ref().unwrap().kind, "run_process");

        let websocket_json = RunnerEnvelope::Request {
            request: request.clone(),
        }
        .to_json()
        .unwrap();
        match RunnerEnvelope::from_slice(websocket_json.as_bytes()).unwrap() {
            RunnerEnvelope::Request { request: decoded } => {
                assert_eq!(decoded.process, request.process);
                assert_eq!(decoded.command, "");
                assert_eq!(decoded.kind, "run_process");
            }
            other => panic!("expected request, got {:?}", other.kind()),
        }

        let frame = encode_quic_frame(&RunnerEnvelope::Request {
            request: request.clone(),
        })
        .unwrap();
        let mut reader = frame.as_slice();
        match read_quic_frame(&mut reader).await.unwrap() {
            RunnerEnvelope::Request { request: decoded } => {
                assert_eq!(decoded.process, request.process);
                assert_eq!(decoded.command, "");
                assert_eq!(decoded.kind, "run_process");
            }
            other => panic!("expected request, got {:?}", other.kind()),
        }
    }

    #[tokio::test]
    async fn structured_process_job_request_round_trips_polling_websocket_and_quic() {
        let request = sample_process_job_request();
        let polling: RunnerPollResponse = serde_json::from_value(
            serde_json::to_value(RunnerPollResponse {
                success: true,
                request: Some(request.clone()),
                error: None,
                project_inventory: None,
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(polling.request.as_ref().unwrap().process, request.process);
        assert_eq!(polling.request.as_ref().unwrap().command, "");
        assert_eq!(polling.request.as_ref().unwrap().kind, "start_process_job");
        assert!(polling.request.as_ref().unwrap().script.is_none());

        let websocket_json = RunnerEnvelope::Request {
            request: request.clone(),
        }
        .to_json()
        .unwrap();
        match RunnerEnvelope::from_slice(websocket_json.as_bytes()).unwrap() {
            RunnerEnvelope::Request { request: decoded } => {
                assert_eq!(decoded.process, request.process);
                assert_eq!(decoded.command, "");
                assert_eq!(decoded.kind, "start_process_job");
                assert!(decoded.script.is_none());
            }
            other => panic!("expected request, got {:?}", other.kind()),
        }

        let frame = encode_quic_frame(&RunnerEnvelope::Request {
            request: request.clone(),
        })
        .unwrap();
        let mut reader = frame.as_slice();
        match read_quic_frame(&mut reader).await.unwrap() {
            RunnerEnvelope::Request { request: decoded } => {
                assert_eq!(decoded.process, request.process);
                assert_eq!(decoded.command, "");
                assert_eq!(decoded.kind, "start_process_job");
                assert!(decoded.script.is_none());
            }
            other => panic!("expected request, got {:?}", other.kind()),
        }
    }

    #[tokio::test]
    async fn structured_script_request_round_trips_polling_websocket_and_quic() {
        let request = sample_script_request();
        let polling: RunnerPollResponse = serde_json::from_value(
            serde_json::to_value(RunnerPollResponse {
                success: true,
                request: Some(request.clone()),
                error: None,
                project_inventory: None,
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(polling.request.as_ref().unwrap().script, request.script);
        assert_eq!(polling.request.as_ref().unwrap().command, "");
        assert_eq!(polling.request.as_ref().unwrap().kind, "run_script");
        assert!(polling.request.as_ref().unwrap().process.is_none());

        let websocket_json = RunnerEnvelope::Request {
            request: request.clone(),
        }
        .to_json()
        .unwrap();
        assert!(!websocket_json.contains(r#""command":"printf"#));
        match RunnerEnvelope::from_slice(websocket_json.as_bytes()).unwrap() {
            RunnerEnvelope::Request { request: decoded } => {
                assert_eq!(decoded.script, request.script);
                assert_eq!(decoded.command, "");
                assert_eq!(decoded.kind, "run_script");
                assert!(decoded.process.is_none());
            }
            other => panic!("expected request, got {:?}", other.kind()),
        }

        let frame = encode_quic_frame(&RunnerEnvelope::Request {
            request: request.clone(),
        })
        .unwrap();
        let mut reader = frame.as_slice();
        match read_quic_frame(&mut reader).await.unwrap() {
            RunnerEnvelope::Request { request: decoded } => {
                assert_eq!(decoded.script, request.script);
                assert_eq!(decoded.command, "");
                assert_eq!(decoded.kind, "run_script");
                assert!(decoded.process.is_none());
            }
            other => panic!("expected request, got {:?}", other.kind()),
        }
    }

    #[tokio::test]
    async fn structured_script_job_request_round_trips_polling_websocket_and_quic() {
        let request = sample_script_job_request();
        let polling: RunnerPollResponse = serde_json::from_value(
            serde_json::to_value(RunnerPollResponse {
                success: true,
                request: Some(request.clone()),
                error: None,
                project_inventory: None,
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(polling.request.as_ref().unwrap().script, request.script);
        assert_eq!(polling.request.as_ref().unwrap().command, "");
        assert_eq!(polling.request.as_ref().unwrap().kind, "start_script_job");
        assert!(polling.request.as_ref().unwrap().process.is_none());

        let websocket_json = RunnerEnvelope::Request {
            request: request.clone(),
        }
        .to_json()
        .unwrap();
        assert!(!websocket_json.contains(r#""command":"printf"#));
        match RunnerEnvelope::from_slice(websocket_json.as_bytes()).unwrap() {
            RunnerEnvelope::Request { request: decoded } => {
                assert_eq!(decoded.script, request.script);
                assert_eq!(decoded.command, "");
                assert_eq!(decoded.kind, "start_script_job");
                assert!(decoded.process.is_none());
            }
            other => panic!("expected request, got {:?}", other.kind()),
        }

        let frame = encode_quic_frame(&RunnerEnvelope::Request {
            request: request.clone(),
        })
        .unwrap();
        let mut reader = frame.as_slice();
        match read_quic_frame(&mut reader).await.unwrap() {
            RunnerEnvelope::Request { request: decoded } => {
                assert_eq!(decoded.script, request.script);
                assert_eq!(decoded.command, "");
                assert_eq!(decoded.kind, "start_script_job");
                assert!(decoded.process.is_none());
            }
            other => panic!("expected request, got {:?}", other.kind()),
        }
    }

    #[test]
    fn b2_capabilities_do_not_imply_structured_execution_jobs() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(
                r#"{"shell":true,"async_jobs":true,"structured_validation_argv":true,"structured_process_argv":true,"structured_script_payload":true}"#,
            )
            .unwrap();
        assert!(capabilities.structured_validation_argv);
        assert!(!capabilities.structured_go_test_json);
        assert!(capabilities.structured_process_argv);
        assert!(capabilities.structured_script_payload);
        assert!(!capabilities.structured_script_javascript);
        assert!(!capabilities.structured_script_typescript);
        assert!(capabilities.async_jobs);
        assert!(!capabilities.structured_execution_jobs);
        assert!(!RunnerCapabilities::default().structured_script_payload);
        assert!(!RunnerCapabilities::default().structured_execution_jobs);
    }

    #[test]
    fn legacy_capabilities_do_not_imply_structured_process_argv() {
        let capabilities: RunnerCapabilities =
            serde_json::from_str(r#"{"shell":true,"structured_validation_argv":true}"#).unwrap();
        assert!(capabilities.structured_validation_argv);
        assert!(!capabilities.structured_go_test_json);
        assert!(!capabilities.structured_process_argv);
        assert!(!capabilities.structured_script_payload);
        assert!(!capabilities.structured_script_javascript);
        assert!(!capabilities.structured_script_typescript);
        assert!(!capabilities.structured_execution_jobs);
    }

    #[test]
    fn process_argv_validation_is_bounded_and_rejects_shell_command_modes() {
        let valid = ShellProcessArgv {
            executable: "tool".to_string(),
            args: vec!["a".repeat(8_000), "b".repeat(7_994)],
        };
        assert!(validate_process_argv(&valid).is_ok());

        let oversized = ShellProcessArgv {
            executable: "tool".to_string(),
            args: vec!["a".repeat(8_000), "b".repeat(7_995)],
        };
        assert!(validate_process_argv(&oversized)
            .unwrap_err()
            .contains("maximum total"));

        for invalid in [
            ShellProcessArgv {
                executable: "x".repeat(PROCESS_EXECUTABLE_MAX_BYTES + 1),
                args: Vec::new(),
            },
            ShellProcessArgv {
                executable: "bad\0program".to_string(),
                args: Vec::new(),
            },
            ShellProcessArgv {
                executable: "tool".to_string(),
                args: vec![String::new(); PROCESS_ARG_MAX_COUNT + 1],
            },
            ShellProcessArgv {
                executable: "tool".to_string(),
                args: vec!["x".repeat(PROCESS_ARG_MAX_BYTES + 1)],
            },
            ShellProcessArgv {
                executable: "tool".to_string(),
                args: vec!["bad\0arg".to_string()],
            },
        ] {
            assert!(validate_process_argv(&invalid).is_err());
        }

        for (executable, args) in [
            ("sh", vec!["-c".to_string(), "echo unsafe".to_string()]),
            (
                "bash.exe",
                vec!["-lc".to_string(), "echo unsafe".to_string()],
            ),
            (
                "powershell.exe",
                vec![
                    "-NoProfile".to_string(),
                    "-Command".to_string(),
                    "echo unsafe".to_string(),
                ],
            ),
            (
                "cmd.exe",
                vec![
                    "/D".to_string(),
                    "/C".to_string(),
                    "echo unsafe".to_string(),
                ],
            ),
        ] {
            assert!(validate_process_argv(&ShellProcessArgv {
                executable: executable.to_string(),
                args,
            })
            .unwrap_err()
            .contains("shell command mode"));
        }
    }

    #[test]
    fn javascript_script_language_is_canonical_and_uses_mjs() {
        assert_eq!(ShellScriptLanguage::Javascript.as_str(), "javascript");
        assert_eq!(ShellScriptLanguage::Javascript.file_extension(), ".mjs");
        assert_eq!(
            serde_json::to_string(&ShellScriptLanguage::Javascript).unwrap(),
            "\"javascript\""
        );
        assert_eq!(
            serde_json::from_str::<ShellScriptLanguage>("\"javascript\"").unwrap(),
            ShellScriptLanguage::Javascript
        );
        assert!(serde_json::from_str::<ShellScriptLanguage>("\"js\"").is_err());
    }

    #[test]
    fn python_script_language_is_canonical_and_uses_py() {
        assert_eq!(ShellScriptLanguage::Python.as_str(), "python");
        assert_eq!(ShellScriptLanguage::Python.file_extension(), ".py");
        assert_eq!(
            serde_json::to_string(&ShellScriptLanguage::Python).unwrap(),
            "\"python\""
        );
        assert!(serde_json::from_str::<ShellScriptLanguage>("\"python3\"").is_err());
    }

    #[test]
    fn typescript_script_language_is_canonical_and_uses_mts() {
        assert_eq!(ShellScriptLanguage::Typescript.as_str(), "typescript");
        assert_eq!(ShellScriptLanguage::Typescript.file_extension(), ".mts");
        assert_eq!(
            serde_json::to_string(&ShellScriptLanguage::Typescript).unwrap(),
            "\"typescript\""
        );
        assert_eq!(
            serde_json::from_str::<ShellScriptLanguage>("\"typescript\"").unwrap(),
            ShellScriptLanguage::Typescript
        );
        assert!(serde_json::from_str::<ShellScriptLanguage>("\"ts\"").is_err());
    }

    #[test]
    fn durable_job_execution_lifetime_ceiling_depends_on_execution_form() {
        assert_eq!(PROCESS_TIMEOUT_MAX_SECS, 604_800);
        assert_eq!(SCRIPT_TIMEOUT_MAX_SECS, 604_800);
        assert_eq!(STRUCTURED_EXECUTION_TIMEOUT_MAX_SECS, 3_600);
        assert_eq!(STRUCTURED_EXECUTION_DIRECT_SYNC_TIMEOUT_MAX_SECS, 120);
        assert_eq!(
            job_execution_timeout_max_secs("project_build"),
            PROCESS_TIMEOUT_MAX_SECS
        );
        assert_eq!(
            job_execution_timeout_max_secs("run_process"),
            PROCESS_TIMEOUT_MAX_SECS
        );
        assert_eq!(
            job_execution_timeout_max_secs("run_detached_process"),
            PROCESS_TIMEOUT_MAX_SECS
        );
        assert_eq!(
            job_execution_timeout_max_secs("run_script"),
            SCRIPT_TIMEOUT_MAX_SECS
        );
        assert_eq!(
            job_execution_timeout_max_secs("shell"),
            RAW_SHELL_JOB_TIMEOUT_MAX_SECS
        );
        assert_eq!(RAW_SHELL_JOB_TIMEOUT_MAX_SECS, 86_400);
        for kind in ["validation", "run_skill_resource", "unknown"] {
            assert_eq!(
                job_execution_timeout_max_secs(kind),
                STRUCTURED_EXECUTION_TIMEOUT_MAX_SECS
            );
        }
    }

    #[test]
    fn script_request_validation_is_bounded_and_allows_whitespace_only_content() {
        let valid = ShellScriptPayload {
            language: ShellScriptLanguage::Sh,
            script: " \n".to_string(),
            args: vec!["a".repeat(8_000), "b".repeat(7_998)],
        };
        assert!(validate_script_request(
            &valid,
            Some(&"i".repeat(SCRIPT_STDIN_MAX_BYTES)),
            Some("."),
            SCRIPT_TIMEOUT_MAX_SECS,
        )
        .is_ok());

        let invalid_payloads = [
            ShellScriptPayload {
                language: ShellScriptLanguage::Sh,
                script: String::new(),
                args: Vec::new(),
            },
            ShellScriptPayload {
                language: ShellScriptLanguage::Bash,
                script: "x".repeat(SCRIPT_MAX_BYTES + 1),
                args: Vec::new(),
            },
            ShellScriptPayload {
                language: ShellScriptLanguage::Powershell,
                script: "bad\0script".to_string(),
                args: Vec::new(),
            },
            ShellScriptPayload {
                language: ShellScriptLanguage::Sh,
                script: "true".to_string(),
                args: vec![String::new(); SCRIPT_ARG_MAX_COUNT + 1],
            },
            ShellScriptPayload {
                language: ShellScriptLanguage::Sh,
                script: "true".to_string(),
                args: vec!["x".repeat(SCRIPT_ARG_MAX_BYTES + 1)],
            },
            ShellScriptPayload {
                language: ShellScriptLanguage::Sh,
                script: "true".to_string(),
                args: vec!["bad\0arg".to_string()],
            },
            ShellScriptPayload {
                language: ShellScriptLanguage::Sh,
                script: "true".to_string(),
                args: vec!["a".repeat(8_000), "b".repeat(8_000)],
            },
        ];
        for payload in invalid_payloads {
            assert!(validate_script_request(&payload, None, None, 60).is_err());
        }
        assert!(validate_script_request(
            &valid,
            Some(&"i".repeat(SCRIPT_STDIN_MAX_BYTES + 1)),
            None,
            60,
        )
        .is_err());
        assert!(validate_script_request(&valid, Some("bad\0stdin"), None, 60).is_err());
        assert!(validate_script_request(
            &valid,
            None,
            Some(&"c".repeat(SCRIPT_CWD_MAX_BYTES + 1)),
            60,
        )
        .is_err());
        assert!(validate_script_request(&valid, None, Some("bad\0cwd"), 60).is_err());
        assert!(validate_script_request(&valid, None, None, 21_600).is_ok());
        assert!(validate_script_request(&valid, None, None, 0).is_err());
        assert!(validate_script_request(&valid, None, None, SCRIPT_TIMEOUT_MAX_SECS + 1).is_err());
    }

    #[test]
    fn cmd_is_not_a_script_language() {
        let error = serde_json::from_value::<ShellScriptLanguage>(serde_json::json!("cmd"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown variant"), "{error}");
    }

    #[test]
    fn persistent_shell_request_and_result_envelopes_round_trip() {
        let request: RunnerRequest = serde_json::from_value(serde_json::json!({
            "request_id": "req-shell-1",
            "client_id": "ws-1",
            "kind": "persistent_shell",
            "command": "",
            "timeout_secs": 35,
            "requested_by": "tester",
            "created_at": 123,
            "persistent_shell": {
                "action": "exec",
                "shell_id": "wc_shell_1234",
                "workflow_session_id": "wc_sess_1234",
                "runtime_project_id": "agent:ws-1:demo",
                "command": "printf ready",
                "timeout_secs": 30,
                "purpose": "test"
            }
        }))
        .unwrap();
        let request_json = RunnerEnvelope::Request { request }.to_json().unwrap();
        match RunnerEnvelope::from_slice(request_json.as_bytes()).unwrap() {
            RunnerEnvelope::Request { request } => {
                let operation = request.persistent_shell.unwrap();
                assert_eq!(operation.action, "exec");
                assert_eq!(operation.shell_id, "wc_shell_1234");
                assert_eq!(operation.command.as_deref(), Some("printf ready"));
            }
            other => panic!("expected request, got {:?}", other.kind()),
        }

        let result = PersistentShellResult {
            shell_id: "wc_shell_1234".to_string(),
            workflow_session_id: "wc_sess_1234".to_string(),
            runtime_project_id: "agent:ws-1:demo".to_string(),
            shell_state: "running".to_string(),
            execution_state: "completed".to_string(),
            command_started: true,
            command_completed: true,
            exit_code: Some(0),
            stdout: "ready".to_string(),
            stderr: String::new(),
            stdout_truncated: false,
            stderr_truncated: false,
            duration_ms: 4,
            cwd: Some("/srv/demo".to_string()),
            initial_cwd: None,
            shell: None,
            profile: None,
            created_at: None,
            last_activity_at: Some(124),
            busy: false,
            already_closed: false,
            close_reason: None,
            error_code: None,
            error: None,
        };
        let result_json = RunnerEnvelope::PersistentShellResult {
            payload: RunnerPersistentShellResultRequest {
                client_id: "ws-1".to_string(),
                runner_instance_id: "11111111-1111-1111-1111-111111111111".to_string(),
                request_id: "req-shell-1".to_string(),
                result: result.clone(),
            },
        }
        .to_json()
        .unwrap();
        assert!(result_json.contains(r#""type":"persistent_shell_result""#));
        match RunnerEnvelope::from_slice(result_json.as_bytes()).unwrap() {
            RunnerEnvelope::PersistentShellResult { payload } => {
                assert_eq!(payload.request_id, "req-shell-1");
                assert_eq!(payload.result, result);
            }
            other => panic!("expected persistent shell result, got {:?}", other.kind()),
        }
    }

    #[test]
    fn result_and_job_update_envelopes_round_trip() {
        let result_env = RunnerEnvelope::Result {
            payload: RunnerResultPayload {
                result: RunnerResultRequest {
                    client_id: "ws-1".to_string(),
                    runner_instance_id: "11111111-1111-1111-1111-111111111111".to_string(),
                    request_id: "req-1".to_string(),
                    exit_code: Some(0),
                    stdout: Some("hi".to_string()),
                    stderr: None,
                    stdout_truncated: false,
                    stderr_truncated: false,
                    duration_ms: Some(5),
                    error: None,
                },
                command_execution_state: Some(ShellCommandExecutionState::Completed),
                mcp_gateway: None,
                plugin_gateway: None,
                coding_agent: None,
            },
        };
        let json = result_env.to_json().unwrap();
        assert!(json.contains(r#""type":"result""#));
        match RunnerEnvelope::from_slice(json.as_bytes()).unwrap() {
            RunnerEnvelope::Result { payload } => {
                assert_eq!(payload.result.exit_code, Some(0));
                assert_eq!(
                    payload.command_execution_state,
                    Some(ShellCommandExecutionState::Completed)
                );
            }
            other => panic!("expected result, got {:?}", other.kind()),
        }

        let job_env = RunnerEnvelope::JobUpdate {
            payload: RunnerJobUpdateRequest {
                client_id: "ws-1".to_string(),
                runner_instance_id: "11111111-1111-1111-1111-111111111111".to_string(),
                job_id: "job-1".to_string(),
                request_id: Some("req-1".to_string()),
                update_seq: None,
                status: "running".to_string(),
                stdout_chunk: Some("out".to_string()),
                stderr_chunk: None,
                log_snapshot: None,
                exit_code: None,
                duration_ms: None,
                error: None,
                command_execution_state: None,
                validation_progress: None,
                test_count_evidence: None,
                format_mutation: None,
                build_artifacts: None,
                activity: None,
                finished: false,
            },
        };
        let json = job_env.to_json().unwrap();
        assert!(json.contains(r#""type":"job_update""#));
        assert!(!json.contains("\"stdout_tail\""));
        assert!(!json.contains("\"stderr_tail\""));
        match RunnerEnvelope::from_slice(json.as_bytes()).unwrap() {
            RunnerEnvelope::JobUpdate { payload } => assert_eq!(payload.job_id, "job-1"),
            other => panic!("expected job_update, got {:?}", other.kind()),
        }
    }

    #[test]
    fn job_update_accepts_retired_null_tail_fields_for_v04_rolling_compat() {
        let legacy = serde_json::json!({
            "type": "job_update",
            "client_id": "ws-1",
            "agent_instance_id": "11111111-1111-1111-1111-111111111111",
            "job_id": "job-v04",
            "request_id": "req-v04",
            "status": "running",
            "stdout_chunk": null,
            "stderr_chunk": null,
            "stdout_tail": null,
            "stderr_tail": null,
            "finished": false
        });
        let bytes = serde_json::to_vec(&legacy).unwrap();
        let decoded = RunnerEnvelope::from_slice(&bytes).unwrap();
        match &decoded {
            RunnerEnvelope::JobUpdate { payload } => {
                assert_eq!(payload.job_id, "job-v04");
                assert!(payload.stdout_chunk.is_none());
                assert!(payload.stderr_chunk.is_none());
            }
            other => panic!("expected job_update, got {:?}", other.kind()),
        }

        let reencoded = decoded.to_json().unwrap();
        assert!(!reencoded.contains("\"stdout_tail\""));
        assert!(!reencoded.contains("\"stderr_tail\""));
    }

    #[test]
    fn legacy_job_update_and_snapshot_default_structured_lifecycle_to_absent() {
        let update: RunnerJobUpdateRequest = serde_json::from_value(serde_json::json!({
            "client_id": "ws-1",
            "agent_instance_id": "11111111-1111-1111-1111-111111111111",
            "job_id": "job-legacy",
            "status": "completed",
            "exit_code": 0,
            "finished": true
        }))
        .unwrap();
        assert_eq!(update.command_execution_state, None);
        assert_eq!(update.activity, None);

        let inventory = reconciliation_inventory();
        let encoded = serde_json::to_value(&inventory).unwrap();
        assert!(encoded["jobs"][0].get("command_execution_state").is_none());
        assert!(encoded["jobs"][0].get("activity").is_none());
        let decoded: ShellJobInventory = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.jobs[0].command_execution_state, None);
        assert_eq!(decoded.jobs[0].activity, None);
    }

    #[test]
    fn ping_pong_error_envelopes_round_trip() {
        let ping = RunnerEnvelope::Ping { ts: 1700000000 };
        let json = ping.to_json().unwrap();
        assert_eq!(json, r#"{"type":"ping","ts":1700000000}"#);
        match RunnerEnvelope::from_slice(json.as_bytes()).unwrap() {
            RunnerEnvelope::Ping { ts } => assert_eq!(ts, 1700000000),
            other => panic!("expected ping, got {:?}", other.kind()),
        }

        let err = RunnerEnvelope::Error {
            code: "bad_request".to_string(),
            message: "nope".to_string(),
        };
        let json = err.to_json().unwrap();
        assert!(json.contains(r#""type":"error""#));
        match RunnerEnvelope::from_slice(json.as_bytes()).unwrap() {
            RunnerEnvelope::Error { code, message } => {
                assert_eq!(code, "bad_request");
                assert_eq!(message, "nope");
            }
            other => panic!("expected error, got {:?}", other.kind()),
        }
    }

    #[test]
    fn runtime_metadata_and_legacy_poll_payloads_round_trip() {
        let env = RunnerEnvelope::RuntimeMetadata {
            file_access: None,
            job_capacity: None,
            tool_providers: sample_tool_providers(),
            computer_session_availability: None,
            computer_control_epoch: None,
            mcp_gateway_providers: Some(vec![crate::mcp_gateway::McpGatewayProvider {
                provider_id: "blender".to_string(),
                provider_instance_id: "instance-1".to_string(),
                name: "Blender".to_string(),
            }]),
        };
        let json = env.to_json().unwrap();
        assert!(json.contains(r#""type":"runtime_metadata""#));
        assert!(json.contains(r#""last_error_code":null"#));
        assert!(matches!(
            RunnerEnvelope::from_slice(json.as_bytes()).unwrap(),
            RunnerEnvelope::RuntimeMetadata { .. }
        ));

        let legacy = r#"{"client_id":"oe","agent_instance_id":"inst","projects":null}"#;
        let payload: RunnerPollPayload = serde_json::from_str(legacy).unwrap();
        assert_eq!(payload.request.client_id, "oe");
        assert!(payload.file_access.is_none());
        assert!(payload.job_capacity.is_none());
        assert!(payload.tool_providers.is_none());
        assert!(payload.mcp_gateway_providers.is_none());
    }

    #[test]
    fn capacity_metadata_is_optional_and_legacy_decoders_ignore_it() {
        #[derive(Deserialize)]
        struct LegacyMetadata {
            tool_providers: ToolProvidersStatus,
        }
        let envelope = RunnerEnvelope::RuntimeMetadata {
            file_access: Some(RunnerFileAccessPolicy {
                allow_cwd_anywhere: false,
                allowed_roots: vec!["/reloaded".into()],
            }),
            job_capacity: Some(RunnerJobCapacity {
                generation: 7,
                limit: 32,
            }),
            tool_providers: sample_tool_providers(),
            mcp_gateway_providers: None,
            computer_session_availability: None,
            computer_control_epoch: None,
        };
        let mut json = serde_json::to_value(&envelope).unwrap();
        let old: LegacyMetadata = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(
            old.tool_providers.config_reload.generation,
            sample_tool_providers().config_reload.generation
        );
        assert_eq!(
            json["file_access"]["allowed_roots"],
            serde_json::json!(["/reloaded"])
        );
        json.as_object_mut().unwrap().remove("file_access");
        json.as_object_mut().unwrap().remove("job_capacity");
        assert!(matches!(
            serde_json::from_value::<RunnerEnvelope>(json).unwrap(),
            RunnerEnvelope::RuntimeMetadata {
                file_access: None,
                job_capacity: None,
                ..
            }
        ));
        let poll = RunnerPollPayload {
            file_access: None,
            job_capacity: Some(RunnerJobCapacity {
                generation: 7,
                limit: 32,
            }),
            request: RunnerPollRequest {
                client_id: "runner".into(),
                runner_instance_id: "instance".into(),
            },
            tool_providers: None,
            mcp_gateway_providers: None,
            computer_session_availability: None,
            computer_control_epoch: None,
            project_inventory_page: None,
        };
        let json = serde_json::to_value(&poll).unwrap();
        let old: RunnerPollRequest = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(old.client_id, "runner");
        assert_eq!(
            serde_json::from_value::<RunnerPollPayload>(json)
                .unwrap()
                .job_capacity,
            poll.job_capacity
        );
    }

    #[test]
    fn goodbye_envelope_round_trips_and_reason_is_optional() {
        let env = RunnerEnvelope::Goodbye {
            reason: Some("shutdown".to_string()),
        };
        let json = env.to_json().unwrap();
        assert!(json.contains(r#""type":"goodbye""#));
        assert!(json.contains(r#""reason":"shutdown""#));
        match RunnerEnvelope::from_slice(json.as_bytes()).unwrap() {
            RunnerEnvelope::Goodbye { reason } => assert_eq!(reason.as_deref(), Some("shutdown")),
            other => panic!("expected goodbye, got {:?}", other.kind()),
        }

        let env = RunnerEnvelope::Goodbye { reason: None };
        let json = env.to_json().unwrap();
        assert!(json.contains(r#""type":"goodbye""#));
        assert!(!json.contains(r#""reason""#));
        assert!(matches!(
            RunnerEnvelope::from_slice(json.as_bytes()).unwrap(),
            RunnerEnvelope::Goodbye { reason: None }
        ));
    }

    #[test]
    fn invalid_envelope_type_is_rejected() {
        let json = r#"{"type":"not_a_real_variant"}"#;
        assert!(RunnerEnvelope::from_slice(json.as_bytes()).is_err());
    }

    #[test]
    fn registered_envelope_omits_none_fields() {
        let env = RunnerEnvelope::Registered {
            success: true,
            client: None,
            error: None,
        };
        let json = env.to_json().unwrap();
        assert!(json.contains(r#""type":"registered""#));
        assert!(json.contains(r#""success":true"#));
        // client/error are skip_serializing_if None.
        assert!(!json.contains(r#""client""#));
        assert!(!json.contains(r#""error""#));
    }

    #[test]
    fn runner_rust_fields_preserve_historical_transport_wire_keys() {
        let request = sample_register();
        let value = serde_json::to_value(&request).unwrap();
        let object = value
            .as_object()
            .expect("registration must serialize as object");
        assert_eq!(object.get("client_id"), Some(&serde_json::json!("ws-1")));
        assert_eq!(
            object.get("agent_instance_id"),
            Some(&serde_json::json!("11111111-1111-1111-1111-111111111111"))
        );
        assert_eq!(
            object.get("agent_protocol_generation"),
            Some(&serde_json::json!(2))
        );
        assert!(!object.contains_key("runner_instance_id"));
        assert!(!object.contains_key("runner_protocol_generation"));

        let legacy = r#"{
            "client_id": "legacy-runner",
            "agent_instance_id": "legacy-instance",
            "agent_protocol_generation": 2,
            "capabilities": {"shell": true}
        }"#;
        let decoded: RunnerRegisterRequest = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.client_id, "legacy-runner");
        assert_eq!(decoded.runner_instance_id, "legacy-instance");
        assert_eq!(
            decoded.runner_protocol_generation,
            RUNNER_PROTOCOL_GENERATION_V2
        );

        let register = serde_json::to_value(RunnerEnvelope::Register { payload: request }).unwrap();
        assert_eq!(register["type"], "register");
        let request = serde_json::to_value(RunnerEnvelope::Request {
            request: sample_process_request(),
        })
        .unwrap();
        assert_eq!(request["type"], "request");
    }

    #[test]
    fn runner_protocol_compatibility_literals_are_exact() {
        assert_eq!(RUNNER_QUIC_ALPN_V1, "webcodex-runner/1");
    }

    #[test]
    fn register_request_round_trips_agent_instance_id() {
        let req = sample_register();
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains(r#""agent_instance_id":"11111111-1111-1111-1111-111111111111""#));
        let back: RunnerRegisterRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.runner_instance_id,
            "11111111-1111-1111-1111-111111111111"
        );
    }

    #[test]
    fn register_request_without_job_concurrency_limit_deserializes_as_unknown() {
        let json = r#"{
            "client_id": "current-runner",
            "agent_instance_id": "current-instance",
            "agent_protocol_generation": 2,
            "capabilities": {"shell": true}
        }"#;
        let request: RunnerRegisterRequest = serde_json::from_str(json).unwrap();
        assert_eq!(request.job_concurrency_limit, None);
    }

    #[test]
    fn register_request_without_agent_instance_id_is_rejected() {
        // An old Runner that omits agent_instance_id must be rejected at
        // deserialization: the field is now required for correctness.
        let json = r#"{
            "client_id": "oe",
            "capabilities": {"shell": true}
        }"#;
        let err = serde_json::from_str::<RunnerRegisterRequest>(json);
        assert!(err.is_err(), "missing agent_instance_id must be rejected");
    }

    #[test]
    fn runner_result_truncation_evidence_is_additive_and_backward_compatible() {
        let legacy = r#"{
            "client_id": "oe",
            "agent_instance_id": "22222222-2222-2222-2222-222222222222",
            "request_id": "req-legacy",
            "exit_code": 0,
            "stdout": "ok",
            "stderr": ""
        }"#;
        let legacy: RunnerResultRequest = serde_json::from_str(legacy).unwrap();
        assert!(!legacy.stdout_truncated);
        assert!(!legacy.stderr_truncated);

        let current = RunnerResultRequest {
            client_id: "oe".to_string(),
            runner_instance_id: "22222222-2222-2222-2222-222222222222".to_string(),
            request_id: "req-current".to_string(),
            exit_code: Some(0),
            stdout: Some("tail".to_string()),
            stderr: Some("tail".to_string()),
            stdout_truncated: true,
            stderr_truncated: true,
            duration_ms: Some(1),
            error: None,
        };
        let encoded = serde_json::to_string(&current).unwrap();
        assert!(encoded.contains("\"stdout_truncated\":true"));
        assert!(encoded.contains("\"stderr_truncated\":true"));
        let decoded: RunnerResultRequest = serde_json::from_str(&encoded).unwrap();
        assert!(decoded.stdout_truncated);
        assert!(decoded.stderr_truncated);
    }

    #[test]
    fn poll_result_job_update_round_trip_agent_instance_id() {
        let poll = RunnerPollRequest {
            client_id: "oe".to_string(),
            runner_instance_id: "22222222-2222-2222-2222-222222222222".to_string(),
        };
        let json = serde_json::to_string(&poll).unwrap();
        let back: RunnerPollRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.runner_instance_id,
            "22222222-2222-2222-2222-222222222222"
        );

        let result = RunnerResultRequest {
            client_id: "oe".to_string(),
            runner_instance_id: "22222222-2222-2222-2222-222222222222".to_string(),
            request_id: "req-1".to_string(),
            exit_code: Some(0),
            stdout: None,
            stderr: None,
            stdout_truncated: false,
            stderr_truncated: false,
            duration_ms: None,
            error: None,
        };
        let json = serde_json::to_string(&result).unwrap();
        let back: RunnerResultRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.runner_instance_id,
            "22222222-2222-2222-2222-222222222222"
        );

        let job = RunnerJobUpdateRequest {
            client_id: "oe".to_string(),
            runner_instance_id: "22222222-2222-2222-2222-222222222222".to_string(),
            job_id: "job-1".to_string(),
            request_id: None,
            update_seq: None,
            status: "running".to_string(),
            stdout_chunk: None,
            stderr_chunk: None,
            log_snapshot: None,
            exit_code: None,
            duration_ms: None,
            error: None,
            command_execution_state: None,
            validation_progress: None,
            test_count_evidence: None,
            format_mutation: None,
            build_artifacts: None,
            activity: None,
            finished: false,
        };
        let json = serde_json::to_string(&job).unwrap();
        let back: RunnerJobUpdateRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.runner_instance_id,
            "22222222-2222-2222-2222-222222222222"
        );
    }

    #[test]
    fn poll_result_job_update_without_agent_instance_id_are_rejected() {
        assert!(serde_json::from_str::<RunnerPollRequest>(r#"{"client_id":"oe"}"#).is_err());
        assert!(serde_json::from_str::<RunnerResultRequest>(
            r#"{"client_id":"oe","request_id":"r1"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<RunnerJobUpdateRequest>(
            r#"{"client_id":"oe","job_id":"j1","status":"running"}"#
        )
        .is_err());
    }

    #[test]
    fn quic_frame_encode_prefixes_u32_be_length() {
        let env = RunnerEnvelope::Ping { ts: 42 };
        let frame = encode_quic_frame(&env).unwrap();
        // First 4 bytes are the big-endian JSON length.
        let len = u32::from_be_bytes(frame[0..4].try_into().unwrap()) as usize;
        assert_eq!(len, frame.len() - 4);
        // The body is valid JSON containing the ping.
        let body = &frame[4..];
        assert!(std::str::from_utf8(body)
            .unwrap()
            .contains(r#""type":"ping""#));
    }

    #[tokio::test]
    async fn quic_frame_round_trips_through_read_write() {
        use tokio::io::AsyncReadExt;
        let env = RunnerEnvelope::Pong { ts: 99 };
        let mut buf: Vec<u8> = Vec::new();
        write_quic_frame(&mut buf, &env).await.unwrap();
        // Drain the written bytes through a slice reader.
        let mut reader: &[u8] = &buf;
        let back = read_quic_frame(&mut reader).await.unwrap();
        assert!(matches!(back, RunnerEnvelope::Pong { ts: 99 }));
        // The stream is fully consumed.
        let mut tail = Vec::new();
        let n = reader.read_to_end(&mut tail).await.unwrap();
        assert_eq!(n, 0);
    }

    #[tokio::test]
    async fn quic_frame_rejects_oversized_announced_length() {
        // Craft a header announcing a length far above the cap, followed by a
        // tiny body. The codec must reject *before* allocating/reading the
        // announced body.
        let huge = (QUIC_FRAME_MAX_BYTES as u32 + 1).to_be_bytes();
        let mut bad: Vec<u8> = Vec::new();
        bad.extend_from_slice(&huge);
        bad.extend_from_slice(b"{}");
        let mut reader: &[u8] = &bad;
        let err = read_quic_frame(&mut reader).await.unwrap_err();
        match err {
            QuicFrameError::Oversized { len, max } => {
                assert_eq!(len, QUIC_FRAME_MAX_BYTES + 1);
                assert_eq!(max, QUIC_FRAME_MAX_BYTES);
            }
            other => panic!("expected Oversized, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn quic_frame_rejects_malformed_body_and_short_stream() {
        // Announced length says 5 bytes but the body is invalid JSON.
        let mut bad: Vec<u8> = Vec::new();
        bad.extend_from_slice(&5u32.to_be_bytes());
        bad.extend_from_slice(b"notjs");
        let mut reader: &[u8] = &bad;
        let err = read_quic_frame(&mut reader).await.unwrap_err();
        assert!(matches!(err, QuicFrameError::Json(_)), "got {err:?}");

        // Announced length says 10 bytes but the stream ends after 2.
        let mut short: Vec<u8> = Vec::new();
        short.extend_from_slice(&10u32.to_be_bytes());
        short.extend_from_slice(b"ab");
        let mut reader: &[u8] = &short;
        let err = read_quic_frame(&mut reader).await.unwrap_err();
        assert!(matches!(err, QuicFrameError::Malformed(_)), "got {err:?}");

        // Empty stream -> EmptyStream, not Malformed.
        let empty: Vec<u8> = Vec::new();
        let mut reader: &[u8] = &empty;
        let err = read_quic_frame(&mut reader).await.unwrap_err();
        assert!(matches!(err, QuicFrameError::EmptyStream), "got {err:?}");
    }

    #[tokio::test]
    async fn quic_register_codec_round_trips_current_wire_shape() {
        let payload = RunnerRegisterRequest {
            computer_session_availability: None,
            computer_control_epoch: None,
            process_started_at: None,
            build: None,
            client_id: "q-1".to_string(),
            runner_instance_id: "11111111-1111-1111-1111-111111111111".to_string(),
            runner_protocol_generation: RUNNER_PROTOCOL_GENERATION_V2,
            display_name: None,
            owner: None,
            hostname: None,
            capabilities: RunnerCapabilities::default(),
            host_context: None,
            policy: None,
            job_concurrency_limit: None,
            job_inventory: None,
            coding_agent_providers: None,
            coding_agent_inventory: None,
        };
        let frame = QuicRegisterFrame::new(payload, Some("wc_agent_secret".to_string()));
        let encoded = encode_quic_register_frame(&frame).unwrap();
        let json = std::str::from_utf8(&encoded[4..]).unwrap();
        assert!(json.contains(r#""type":"register""#), "json was: {json}");
        assert!(json.contains(r#""client_id":"q-1""#), "json was: {json}");
        assert!(
            json.contains(r#""agent_protocol_generation":2"#),
            "json was: {json}"
        );
        assert!(
            json.contains(r#""capabilities":{"shell":true"#),
            "json was: {json}"
        );
        assert!(
            json.contains(r#""auth_token":"wc_agent_secret""#),
            "json was: {json}"
        );

        let mut reader = encoded.as_slice();
        let (decoded, token) = read_quic_register_frame(&mut reader)
            .await
            .unwrap()
            .into_parts();
        assert_eq!(decoded.client_id, "q-1");
        assert_eq!(
            decoded.runner_protocol_generation,
            RUNNER_PROTOCOL_GENERATION_V2
        );
        assert!(decoded.capabilities.shell);
        assert_eq!(token.as_deref(), Some("wc_agent_secret"));
    }
}

#[cfg(test)]
mod job_activity_contract_tests {
    use super::*;

    #[test]
    fn job_activity_is_closed_bounded_structured_data() {
        let activity: ShellJobActivity = serde_json::from_value(serde_json::json!({
            "state": "working",
            "phase": "validation_check",
            "source": "validation_plan"
        }))
        .unwrap();
        assert!(activity.is_canonical());

        for invalid in [
            serde_json::json!({
                "state": "working",
                "phase": "linking",
                "source": "validation_plan"
            }),
            serde_json::json!({
                "state": "working",
                "phase": "validation_check",
                "source": "arbitrary_stdout"
            }),
            serde_json::json!({
                "state": "working",
                "phase": "validation_check",
                "source": "validation_plan",
                "command": "Bearer secret must never fit here"
            }),
        ] {
            assert!(serde_json::from_value::<ShellJobActivity>(invalid).is_err());
        }
    }
}

#[cfg(test)]
mod filter_canonical_tests {
    use super::*;

    fn cargo_test(filter: &str) -> ShellJobValidationStep {
        ShellJobValidationStep {
            name: "test".to_string(),
            program: "cargo".to_string(),
            args: vec!["test".to_string(), filter.to_string()],
            env: Vec::new(),
        }
    }

    #[test]
    fn step_env_allowlist_gates_canonicality() {
        let mut step = cargo_test("tool_runtime");
        assert!(step.is_canonical());
        step.env
            .push(("CARGO_TARGET_DIR".to_string(), "/state/cache".to_string()));
        assert!(
            step.is_canonical(),
            "allowlisted env key must stay canonical"
        );
        step.env.push(("PATH".to_string(), "/tmp/evil".to_string()));
        assert!(
            !step.is_canonical(),
            "non-allowlisted env keys must break canonicality"
        );
    }

    #[test]
    fn canonical_go_test_accepts_legacy_and_bounded_json_packages() {
        let step = |args: &[&str]| ShellJobValidationStep {
            name: "test".to_string(),
            program: "go".to_string(),
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
            env: Vec::new(),
        };
        assert!(step(&["test", "./..."]).is_canonical());
        assert!(step(&["test", "-json", "./..."]).is_canonical());
        assert!(step(&["test", "-json", "./pkg"]).is_canonical());
        assert!(step(&["test", "-json", ".", "./pkg", "./internal/..."]).is_canonical());
        assert!(step(&["test", "-json", "-run", "TestOne", "./..."]).is_canonical());
        assert!(step(&["test", "-json", "-mod=readonly", "./..."]).is_canonical());
        assert!(
            step(&["test", "-json", "-mod=readonly", "-run", "TestOne", "./...",]).is_canonical()
        );
        assert!(!step(&["test", "-json", "-mod=mod", "./..."]).is_canonical());
        assert!(
            !step(&["test", "-json", "-mod=readonly", "-mod=readonly", "./...",]).is_canonical()
        );
        assert!(!step(&["test", "-v", "./..."]).is_canonical());
        assert!(!step(&["run", "./..."]).is_canonical());
    }

    fn validation_step(name: &str, program: &str, args: &[&str]) -> ShellJobValidationStep {
        ShellJobValidationStep {
            name: name.to_string(),
            program: program.to_string(),
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
            env: Vec::new(),
        }
    }

    fn validation_metadata(
        tool: &str,
        kind: &str,
        step: ShellJobValidationStep,
    ) -> ShellJobValidationMetadata {
        ShellJobValidationMetadata {
            project_validation: None,
            source_fence: None,
            tool: tool.to_string(),
            kind: kind.to_string(),
            steps: vec![step],
            effective_timeout_secs: 1800,
            sync_wait_secs: 10,
            adapter: tool.to_string(),
            validation_target_id: None,
            minimum_tests: None,
            require_tests: None,
            no_run: None,
        }
    }

    #[test]
    fn structured_validation_metadata_binds_tool_kind_and_canonical_step() {
        for metadata in [
            validation_metadata(
                "cargo_fmt",
                "format",
                validation_step("format", "cargo", &["fmt", "--", "--check"]),
            ),
            validation_metadata(
                "cargo_check",
                "check",
                validation_step("check", "cargo", &["check", "--all-targets"]),
            ),
            validation_metadata(
                "cargo_test",
                "test",
                validation_step("test", "cargo", &["test", "tool_runtime"]),
            ),
        ] {
            assert!(metadata.is_valid(), "expected valid metadata: {metadata:?}");
        }

        let metadata = validation_metadata(
            "go_test",
            "test",
            validation_step("test", "go", &["test", "-json", "./..."]),
        );
        assert!(metadata.is_valid());

        let mut wrong_adapter = metadata.clone();
        wrong_adapter.adapter = "cargo_test".to_string();
        assert!(!wrong_adapter.is_valid());

        let mut wrong_kind = metadata.clone();
        wrong_kind.kind = "check".to_string();
        assert!(!wrong_kind.is_valid());

        let mut cargo_assertion = validation_metadata(
            "cargo_test",
            "test",
            validation_step("test", "cargo", &["test", "tool_runtime"]),
        );
        cargo_assertion.minimum_tests = Some(6);
        assert!(cargo_assertion.is_valid());
        cargo_assertion.minimum_tests = Some(0);
        assert!(!cargo_assertion.is_valid());
        cargo_assertion.minimum_tests = Some(CARGO_TEST_MIN_TESTS_MAX + 1);
        assert!(!cargo_assertion.is_valid());

        let mut go_assertion = metadata.clone();
        go_assertion.minimum_tests = Some(1);
        assert!(
            go_assertion.is_valid(),
            "test-count assertion metadata is supported by structured go_test"
        );
        let mut go_vet_assertion = validation_metadata(
            "go_vet",
            "check",
            validation_step("check", "go", &["vet", "./..."]),
        );
        go_vet_assertion.minimum_tests = Some(1);
        assert!(
            !go_vet_assertion.is_valid(),
            "test-count assertion metadata must stay limited to test adapters"
        );

        let plain_go = validation_step("test", "go", &["test", "./..."]);
        assert!(plain_go.is_canonical());
        assert!(!validation_metadata("go_test", "test", plain_go).is_valid());

        let cargo_cross_product = validation_step("test", "cargo", &["test", "tool_runtime"]);
        assert!(cargo_cross_product.is_canonical());
        assert!(!validation_metadata("go_test", "test", cargo_cross_product).is_valid());

        let pytest_cross_product = validation_step("test", "python", &["-m", "pytest"]);
        assert!(pytest_cross_product.is_canonical());
        assert!(!validation_metadata("go_test", "test", pytest_cross_product).is_valid());

        let npm_cross_product = validation_step("test", "npm", &["run", "--silent", "test"]);
        assert!(npm_cross_product.is_canonical());
        assert!(!validation_metadata("go_test", "test", npm_cross_product).is_valid());

        let mut env_injected = metadata;
        env_injected.steps[0]
            .env
            .push(("CARGO_TARGET_DIR".to_string(), "/tmp/cache".to_string()));
        assert!(
            !env_injected.steps[0].is_canonical(),
            "structured go_test rejects per-step environment overrides"
        );
        assert!(!env_injected.is_valid());
    }

    #[test]
    fn canonical_scoped_project_validation_argv_accepts_bounded_package_shapes() {
        let cargo_test = validation_step(
            "test",
            "cargo",
            &["test", "-p", "package-a", "-p", "package-b"],
        );
        assert!(cargo_test.is_canonical());

        let go_vet = validation_step("check", "go", &["vet", "./cmd/...", "./internal"]);
        assert!(go_vet.is_canonical());
        let locked_cargo_test = validation_step(
            "test",
            "cargo",
            &["test", "--locked", "-p", "package-a", "-p", "package-b"],
        );
        assert!(locked_cargo_test.is_canonical());
        let readonly_go_vet =
            validation_step("check", "go", &["vet", "-mod=readonly", "./internal"]);
        assert!(readonly_go_vet.is_canonical());

        for rejected in [
            validation_step("check", "go", &["vet", "not-relative"]),
            validation_step("check", "go", &["vet", "./internal", "--flag"]),
            validation_step("check", "go", &["vet", "-mod=mod", "./internal"]),
            validation_step(
                "test",
                "cargo",
                &["test", "-p", "package-a", "-p", "package-a"],
            ),
        ] {
            assert!(!rejected.is_canonical(), "{rejected:?}");
        }
    }

    #[test]
    fn canonical_cargo_check_argv_accepts_read_only_flags_only() {
        let step = |args: Vec<&str>| ShellJobValidationStep {
            name: "check".to_string(),
            program: "cargo".to_string(),
            args: args.into_iter().map(str::to_string).collect(),
            env: Vec::new(),
        };
        let accepted = [
            vec!["check"],
            vec!["check", "--all-targets"],
            vec!["check", "--locked"],
            vec!["check", "--offline"],
            vec!["check", "--locked", "--offline"],
            vec!["check", "--locked", "-p", "my-crate"],
            vec!["check", "--all-features"],
            vec!["check", "--no-default-features"],
            vec!["check", "--all-targets", "--all-features"],
            vec!["check", "--features", "serde"],
            vec!["check", "--features", "a b"],
            vec!["check", "-p", "my-crate"],
            vec!["check", "-p", "crate-a", "-p", "crate-b"],
            vec![
                "check",
                "--all-targets",
                "-p",
                "my-crate",
                "--features",
                "x",
            ],
        ];
        for args in accepted {
            assert!(
                step(args.clone()).is_canonical(),
                "expected canonical for {args:?}"
            );
        }
        let rejected = [
            vec!["check", "--all-targets", "--all-targets"],
            vec!["check", "--no-run"],
            vec!["check", "--lib"],
            vec!["check", "--features"],
            vec!["check", "--features", ""],
            vec!["check", "--features", "--no-run"],
            vec!["check", "-p", "--all-features"],
            vec!["check", "--features", " "],
            vec!["check", "--features", "  serde"],
            vec!["check", "--features", "serde  "],
            vec!["check", "--features", "line\nbreak"],
            vec!["check", "-p", "tab\tvalue"],
            vec!["check", "-p", "same-crate", "-p", "same-crate"],
            vec!["check", "--manifest-path", "/tmp/Cargo.toml"],
            vec!["check", "--locked", "--locked"],
            vec!["check", "--offline", "--offline"],
            vec!["check", "--locked=true"],
            vec!["check", "--", "--all-targets"],
        ];
        let over_long_value = "a".repeat(CARGO_VALUE_MAX_BYTES + 1);
        let rejected_over_long = vec!["check", "--features", over_long_value.as_str()];
        assert!(
            !step(rejected_over_long.clone()).is_canonical(),
            "expected non-canonical for {rejected_over_long:?}"
        );
        // A feature list at exactly the max length remains canonical.
        let max_len_feature = "a".repeat(CARGO_VALUE_MAX_BYTES);
        assert!(
            step(vec!["check", "--features", max_len_feature.as_str()]).is_canonical(),
            "max-length feature value must stay canonical"
        );
        for args in rejected {
            assert!(
                !step(args.clone()).is_canonical(),
                "expected non-canonical for {args:?}"
            );
        }
    }

    #[test]
    fn canonical_cargo_test_argv_accepts_filter_and_read_only_flags() {
        let step = |args: Vec<&str>| ShellJobValidationStep {
            name: "test".to_string(),
            program: "cargo".to_string(),
            args: args.into_iter().map(str::to_string).collect(),
            env: Vec::new(),
        };
        let accepted = [
            vec!["test"],
            vec!["test", "focused"],
            vec!["test", "--all-targets"],
            vec!["test", "--locked"],
            vec!["test", "--offline"],
            vec!["test", "--locked", "--offline"],
            vec!["test", "focused", "--locked"],
            vec!["test", "--lib"],
            vec!["test", "--lib", "--all-targets", "--no-run"],
            vec!["test", "--no-run"],
            vec!["test", "focused", "--all-features"],
            vec!["test", "--features", "serde", "--no-run"],
            vec!["test", "-p", "my-crate", "--no-default-features"],
        ];
        for args in accepted {
            assert!(
                step(args.clone()).is_canonical(),
                "expected canonical for {args:?}"
            );
        }
        let rejected = [
            vec!["test", "--no-run", "--no-run"],
            vec!["test", "--lib", "--lib"],
            vec!["test", "--no-run", "--all-targets", "--all-targets"],
            vec!["test", "--no-default-features", "--no-default-features"],
            vec!["test", "--all-features", "--all-features"],
            vec!["test", "--features", "--no-run"],
            vec!["test", "-p", "--all-features"],
            vec!["test", "--features", ""],
            vec!["test", "--features", "  serde"],
            vec!["test", "-p", "crate  "],
            vec!["test", "--features", "nul\0byte"],
            vec!["test", "--features", "col\tumn"],
            vec!["test", "--manifest-path", "/tmp/Cargo.toml"],
            vec!["test", "--locked", "--locked"],
            vec!["test", "--offline", "--offline"],
            vec!["test", "--locked=true"],
            vec!["test", "--", "--all-targets"],
        ];
        for args in rejected {
            assert!(
                !step(args.clone()).is_canonical(),
                "expected non-canonical for {args:?}"
            );
        }
    }

    #[test]
    fn cargo_test_filter_arm_is_the_fail_closed_boundary() {
        // The reported failure and its variants: a Cargo option or control
        // bytes smuggled in as a "filter". The Runner-facing canonical contract
        // must reject them independently of the planner so an old server,
        // forged request, or protocol drift cannot redirect the manifest.
        let too_long = "a".repeat(RUST_TEST_FILTER_MAX_BYTES + 1);
        // `--all-features` and `--no-default-features` are in the Cargo flag
        // allowlist, so a flat `["test", "--all-features"]` argv is a legal
        // `cargo test --all-features` and parses as the flag (flat-argv
        // information loss). The rejection of option-like filters belongs to
        // `valid_rust_test_filter` / the planner, not this flat-argv boundary.
        // Every other option is still rejected at the canonical boundary.
        let rejected = [
            "--manifest-path=/tmp/outside/Cargo.toml",
            "--manifest-path",
            "--target-dir=/tmp/outside-target",
            "--package=another-package",
            "--workspace",
            "--all",
            "--doc",
            "--test=another-target",
            "--bench=another-target",
            "--features=unexpected",
            "-Zunstable-options",
            "-h",
            "--help",
            "-",
            "--",
            " --",
            " --help",
            "line\nbreak",
            "line\rbreak",
            "col\tumn",
            "nul\0byte",
            "",
            too_long.as_str(),
        ];
        for filter in rejected {
            assert!(
                !cargo_test(filter).is_canonical(),
                "expected non-canonical for {filter:?}"
            );
        }
        // The option-like values that are allowlisted Cargo flags are rejected
        // as *filters* by the shared contract even though the flat argv parses
        // as the flag.
        for filter in ["--all-features", "--no-default-features"] {
            assert!(
                !valid_rust_test_filter(filter),
                "expected non-canonical filter for {filter:?}"
            );
            assert!(
                cargo_test(filter).is_canonical(),
                "flat argv {filter:?} must parse as the legal Cargo flag"
            );
        }

        // No-filter and valid name substrings (including the max length) remain
        // canonical.
        let no_filter = ShellJobValidationStep {
            name: "test".to_string(),
            program: "cargo".to_string(),
            args: vec!["test".to_string()],
            env: Vec::new(),
        };
        assert!(no_filter.is_canonical());
        let max_len = "a".repeat(RUST_TEST_FILTER_MAX_BYTES);
        for filter in [
            "module::nested::test_name",
            "测试::筛选",
            "name; $(sub)",
            max_len.as_str(),
        ] {
            assert!(
                cargo_test(filter).is_canonical(),
                "expected canonical for {filter:?}"
            );
        }
    }

    #[test]
    fn cargo_value_contract_normalizes_exactly_once_and_fails_closed() {
        // The shared normalization contract used by adapter-owned validation
        // plans and Runner-side canonical-step validation.
        assert_eq!(
            normalize_cargo_value("serde").unwrap(),
            Some("serde".to_string())
        );
        // Multi-word feature lists remain legal.
        assert_eq!(
            normalize_cargo_value("a b").unwrap(),
            Some("a b".to_string())
        );
        assert_eq!(
            normalize_cargo_value("  a  b  ").unwrap(),
            Some("a  b".to_string())
        );
        // Exactly one leading/trailing trim, applied consistently.
        assert_eq!(
            normalize_cargo_value("  serde  ").unwrap(),
            Some("serde".to_string())
        );
        // Blank input means "option omitted".
        assert_eq!(normalize_cargo_value("").unwrap(), None);
        assert_eq!(normalize_cargo_value("   ").unwrap(), None);

        // Option-like values must never be consumed as an option's value.
        assert!(normalize_cargo_value("--no-run").is_err());
        assert!(normalize_cargo_value("--all-features").is_err());
        assert!(normalize_cargo_value("-p").is_err());
        // Control bytes and NUL are rejected.
        assert!(normalize_cargo_value("line\nbreak").is_err());
        assert!(normalize_cargo_value("tab\tvalue").is_err());
        assert!(normalize_cargo_value("nul\0byte").is_err());
        // Over-long values are rejected; the max length is accepted.
        let over_long = "a".repeat(CARGO_VALUE_MAX_BYTES + 1);
        assert!(normalize_cargo_value(&over_long).is_err());
        let max_len_value = "a".repeat(CARGO_VALUE_MAX_BYTES);
        assert_eq!(
            normalize_cargo_value(&max_len_value).unwrap(),
            Some(max_len_value.clone())
        );
    }

    #[test]
    fn go_test_package_scope_is_narrow_bounded_and_canonical() {
        assert_eq!(
            normalize_go_test_packages(None).unwrap(),
            vec!["./...".to_string()]
        );
        for package in [".", "./...", "./pkg", "./pkg/...", "./a_b-C.d/sub"] {
            assert_eq!(
                normalize_go_test_packages(Some(&[package.to_string()])).unwrap(),
                vec![package.to_string()]
            );
        }

        let eight = (0..GO_TEST_PACKAGE_MAX_ITEMS)
            .map(|index| format!("./pkg{index}"))
            .collect::<Vec<_>>();
        assert_eq!(normalize_go_test_packages(Some(&eight)).unwrap(), eight);
        assert!(normalize_go_test_packages(Some(&[])).is_err());
        let nine = (0..=GO_TEST_PACKAGE_MAX_ITEMS)
            .map(|index| format!("./pkg{index}"))
            .collect::<Vec<_>>();
        assert!(normalize_go_test_packages(Some(&nine)).is_err());

        let max = format!("./{}", "a".repeat(GO_TEST_PACKAGE_MAX_BYTES - 2));
        assert!(normalize_go_test_packages(Some(&[max])).is_ok());
        let over = format!("./{}", "a".repeat(GO_TEST_PACKAGE_MAX_BYTES - 1));
        assert!(normalize_go_test_packages(Some(&[over])).is_err());

        for invalid in [
            "../...",
            "/abs",
            "pkg",
            "./",
            "./foo/../bar",
            "./foo/./bar",
            "./foo//bar",
            "./foo\\bar",
            "./foo bar",
            "./foo\tbar",
            "./foo\nbar",
            "./foo\0bar",
            "./foo;bar",
            "./foo$bar",
            "./foo/.../bar",
            "./foo...",
            "./....",
            "--exec=/tmp/x",
        ] {
            assert!(
                normalize_go_test_packages(Some(&[invalid.to_string()])).is_err(),
                "expected invalid package pattern {invalid:?}"
            );
        }

        let focused = ShellJobValidationStep {
            name: "test".to_string(),
            program: "go".to_string(),
            args: vec![
                "test".to_string(),
                "-json".to_string(),
                "./internal/control".to_string(),
                "./internal/node".to_string(),
            ],
            env: Vec::new(),
        };
        assert!(focused.is_structured_go_test_json());
        assert!(focused.is_canonical());

        for args in [
            vec!["test", "-json", "./pkg", "-exec"],
            vec!["test", "-json", "./pkg;go", "./other"],
            vec!["test", "-json", "../..."],
        ] {
            let step = ShellJobValidationStep {
                name: "test".to_string(),
                program: "go".to_string(),
                args: args.into_iter().map(str::to_string).collect(),
                env: Vec::new(),
            };
            assert!(!step.is_structured_go_test_json());
            assert!(!step.is_canonical());
        }
    }

    #[test]
    fn flat_argv_with_option_like_value_is_rejected_by_normalization() {
        // The reported failure and its variants. A value-taking flag must never
        // consume the next Cargo option as its value, whether on `check` or
        // `test`, and regardless of runtime path.
        let check = |args: Vec<&str>| ShellJobValidationStep {
            name: "check".to_string(),
            program: "cargo".to_string(),
            args: args.into_iter().map(str::to_string).collect(),
            env: Vec::new(),
        };
        for args in [
            vec!["check", "--features", "--no-run"],
            vec!["check", "-p", "--all-features"],
            vec!["check", "--features", "-p"],
        ] {
            assert!(
                !check(args.clone()).is_canonical(),
                "expected non-canonical for {args:?}"
            );
        }
        let test = |args: Vec<&str>| ShellJobValidationStep {
            name: "test".to_string(),
            program: "cargo".to_string(),
            args: args.into_iter().map(str::to_string).collect(),
            env: Vec::new(),
        };
        for args in [
            vec!["test", "--features", "--no-run"],
            vec!["test", "-p", "--all-features"],
        ] {
            assert!(
                !test(args.clone()).is_canonical(),
                "expected non-canonical for {args:?}"
            );
        }
    }

    #[test]
    fn filter_boundary_is_flat_argv_information_loss_not_acceptance() {
        // `["test", "--all-features"]` is a legal `cargo test --all-features`
        // and must parse as the flag. It is NOT a legal filter: the planner
        // rejects option-like filters before argv is built. `is_canonical`
        // cannot classify the same flat argv as both legal and illegal.
        let step = cargo_test("--all-features");
        assert!(step.is_canonical(), "flat argv parses as the Cargo flag");
        assert!(
            !valid_rust_test_filter("--all-features"),
            "option-like values must be rejected as filters"
        );
        // --all-features as a filter value must equally never survive as a
        // value-taking argument's value.
        assert!(normalize_cargo_value("--all-features").is_err());
        // The still-forbidden options remain rejected at the canonical
        // boundary when they appear as value-taking values or extra flags.
        for args in [
            vec!["test", "--manifest-path", "/tmp/Cargo.toml"],
            vec!["test", "--target-dir", "/tmp/outside-target"],
            vec!["test", "-Z", "unstable-options"],
        ] {
            assert!(
                !cargo_test_argv(args.clone()).is_canonical(),
                "expected non-canonical for {args:?}"
            );
        }
    }

    fn cargo_test_argv(args: Vec<&str>) -> ShellJobValidationStep {
        ShellJobValidationStep {
            name: "test".to_string(),
            program: "cargo".to_string(),
            args: args.into_iter().map(str::to_string).collect(),
            env: Vec::new(),
        }
    }
}
