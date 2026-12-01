//! Depot-injected authentication identity and credential classification.

use std::path::PathBuf;

use crate::auth::scopes::SCOPE_ADMIN;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    InvalidToken,
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidToken => write!(f, "invalid authentication token"),
        }
    }
}

impl std::error::Error for AuthError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthKind {
    Bootstrap,
    ApiToken,
    AgentToken,
    AccountCredential,
    OAuth2Token,
    SharedKey,
    ProjectCredential,
    OpenAnonymous,
}

#[derive(Debug, Clone)]
pub struct AuthContext {
    pub kind: AuthKind,
    pub user_id: Option<String>,
    pub username: Option<String>,
    pub api_key_id: Option<String>,
    pub role: Option<String>,
    pub scopes: Vec<String>,
    pub is_bootstrap: bool,
    pub token_kind: Option<String>,
    pub allowed_client_id: Option<String>,
    /// SHA-256 of a quick-start shared key or OAuth bridge subject key.
    /// Plaintext shared keys are never retained.
    pub shared_key_hash: Option<String>,
    /// Stable, non-secret identity of the configured project credential.
    pub project_grant_id: Option<String>,
    /// Canonical parent directories an explicitly authorized project-share
    /// subject may admit new Projects from. Populated only for OAuth
    /// project-share subjects whose share was started with `--project-roots`;
    /// every other credential class keeps this empty.
    pub project_root_scopes: Vec<PathBuf>,
}

impl AuthContext {
    pub(crate) fn new(kind: AuthKind) -> Self {
        Self {
            kind,
            user_id: None,
            username: None,
            api_key_id: None,
            role: None,
            scopes: Vec::new(),
            is_bootstrap: false,
            token_kind: None,
            allowed_client_id: None,
            shared_key_hash: None,
            project_grant_id: None,
            project_root_scopes: Vec::new(),
        }
    }

    /// Stable, non-secret credential classification used by durable identity
    /// projections such as workflow-session and action-event attribution.
    pub(crate) fn principal_kind(&self) -> &str {
        match self.kind {
            AuthKind::ApiToken => self.token_kind.as_deref().unwrap_or("api_token"),
            AuthKind::AgentToken => "agent_token",
            AuthKind::AccountCredential => "account_credential",
            AuthKind::OAuth2Token => "oauth2",
            AuthKind::Bootstrap => "bootstrap",
            AuthKind::SharedKey => "shared-key",
            AuthKind::ProjectCredential => "project-credential",
            AuthKind::OpenAnonymous => "open",
        }
    }

    pub fn is_admin(&self) -> bool {
        self.is_bootstrap || self.scopes.iter().any(|scope| scope == SCOPE_ADMIN)
    }

    pub fn has_scope(&self, scope: &str) -> bool {
        self.is_bootstrap
            || self
                .scopes
                .iter()
                .any(|granted| granted == scope || granted == SCOPE_ADMIN)
    }

    pub fn is_bootstrap(&self) -> bool {
        self.is_bootstrap
    }

    pub fn is_agent_token(&self) -> bool {
        matches!(self.kind, AuthKind::AgentToken)
    }

    pub fn is_account_credential(&self) -> bool {
        matches!(self.kind, AuthKind::AccountCredential)
    }

    pub fn is_oauth_token(&self) -> bool {
        matches!(self.kind, AuthKind::OAuth2Token)
    }

    /// Only personal keys identify an operator across that user's OAuth clients.
    /// Unknown non-agent key kinds can also be classified as ApiToken.
    pub(crate) fn personal_user_id(&self) -> Option<&str> {
        if self.kind != AuthKind::ApiToken
            || self.token_kind.as_deref() != Some(crate::models::TOKEN_KIND_USER)
        {
            return None;
        }
        self.user_id.as_deref().filter(|id| !id.trim().is_empty())
    }

    /// Authenticated managed-user identity for Window continuity only.
    /// OAuth bridge/project-share subjects and incomplete identities stay apart.
    /// This does not change observation or Peer authorization principals.
    pub(crate) fn managed_oauth_window_identity(&self) -> Option<(&str, &str)> {
        if self.kind != AuthKind::OAuth2Token || self.token_kind.as_deref() != Some("oauth2") {
            return None;
        }
        let user = self.user_id.as_deref().filter(|id| !id.trim().is_empty())?;
        let client = self
            .allowed_client_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())?;
        Some((user, client))
    }

    pub fn is_oauth_shared_key_subject(&self) -> bool {
        self.is_oauth_token() && self.token_kind.as_deref() == Some("oauth2_shared_key")
    }

    pub fn is_oauth_project_subject(&self) -> bool {
        self.is_oauth_token()
            && self.token_kind.as_deref() == Some(super::PROJECT_SHARE_OAUTH_TOKEN_KIND)
            && self.project_grant_id.is_some()
    }

    pub fn is_shared_key(&self) -> bool {
        matches!(self.kind, AuthKind::SharedKey)
    }

    pub fn is_project_credential(&self) -> bool {
        matches!(self.kind, AuthKind::ProjectCredential)
    }

    /// Model/API credentials whose Runner visibility is constrained to one
    /// ProjectGrant. Runner Agent Tokens deliberately do not participate: they
    /// are transport credentials and are rejected from model/API surfaces.
    pub(crate) fn is_project_scoped_model_subject(&self) -> bool {
        self.is_project_credential() || self.is_oauth_project_subject()
    }

    pub fn is_open_anonymous(&self) -> bool {
        matches!(self.kind, AuthKind::OpenAnonymous)
    }

    pub fn is_lightweight(&self) -> bool {
        self.is_shared_key() || self.is_open_anonymous()
    }

    /// Credential-level admin authority. User role is legacy identity metadata.
    pub fn is_admin_caller(&self) -> bool {
        self.is_admin()
    }

    /// Resolve the authenticated caller's username, if any. Bootstrap callers
    /// do not have a username.
    pub fn caller_username(&self) -> Option<&str> {
        if self.is_bootstrap {
            None
        } else {
            self.username.as_deref()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn principal_kind_vocabulary_is_stable_for_durable_attribution() {
        let cases = [
            (AuthKind::Bootstrap, None, "bootstrap"),
            (AuthKind::ApiToken, None, "api_token"),
            (AuthKind::ApiToken, Some("user"), "user"),
            (AuthKind::AgentToken, Some("agent"), "agent_token"),
            (
                AuthKind::AccountCredential,
                Some("account"),
                "account_credential",
            ),
            (AuthKind::OAuth2Token, Some("oauth2_shared_key"), "oauth2"),
            (AuthKind::SharedKey, Some("shared-key"), "shared-key"),
            (
                AuthKind::ProjectCredential,
                Some("project"),
                "project-credential",
            ),
            (AuthKind::OpenAnonymous, Some("open"), "open"),
        ];

        for (kind, token_kind, expected) in cases {
            let mut auth = AuthContext::new(kind);
            auth.token_kind = token_kind.map(str::to_string);
            assert_eq!(auth.principal_kind(), expected, "kind: {kind:?}");
        }
    }
}

#[cfg(test)]
mod credential_authority_tests {
    use super::*;

    #[test]
    fn admin_is_credential_authority_only() {
        let mut auth = AuthContext::new(AuthKind::ApiToken);
        auth.role = Some("admin".into());
        auth.scopes = vec!["account:manage".into()];
        assert!(!auth.is_admin_caller());
        assert!(!auth.has_scope(SCOPE_ADMIN));
        auth.role = Some("user".into());
        auth.scopes = vec![SCOPE_ADMIN.into()];
        assert!(auth.is_admin_caller());
        assert!(auth.has_scope("project:write"));
        let bootstrap = super::super::bootstrap_context();
        assert!(bootstrap.is_admin_caller());
        assert!(bootstrap.has_scope("account:manage"));
    }
}
