//! Three-tier configuration scope model, in-page instance target resolution,
//! cross-instance usage filtering, and `@host` global-search query parsing.
//!
//! ## Configuration Tiers
//!
//! 1. [`ConfigScopeTier::ClientLocal`] — Pure desktop-client preferences
//!    (General, Appearance, Workbench, Connections, Shortcuts, Developer,
//!    About). Never displays an in-page instance picker and is never affected
//!    by switching instances.
//! 2. [`ConfigScopeTier::InstanceScoped`] — Surfaces that read and mutate a
//!    single Vibex runtime's authority state (Management Center, Forge Hub,
//!    and the 10 instance-level Settings sections). Shows an in-page
//!    `InstanceScopePicker` pill whenever remote instances exist, allowing the
//!    user to manage another instance without disturbing `active_authority_id`
//!    or the sidebar's `All` / `Online` scope.
//! 3. [`ConfigScopeTier::CrossInstance`] — Analytical / discovery surfaces
//!    (Usage statistics, Global search) that default to aggregating across all
//!    online instances and can narrow to a specific host on demand.

use crate::remote_client::LOCAL_RUNTIME_ID;
use vibex_desktop_model::SidebarRuntimeScope;

/// Architectural configuration scope tier for a desktop surface or settings
/// section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigScopeTier {
    /// Local desktop client preference; unaffected by remote instance switches.
    ClientLocal,
    /// Reads and mutates one specific Vibex runtime authority.
    InstanceScoped,
    /// Aggregates across multiple online runtimes with optional host filtering.
    CrossInstance,
}

/// Tracks the user's in-page configuration target for [`ConfigScopeTier::InstanceScoped`]
/// surfaces (Management Center, Forge Hub, and instance-scoped Settings pages).
///
/// Leaving `explicit_override` as `None` follows the sidebar/focal context
/// automatically; choosing an instance in the in-page `InstanceScopePicker`
/// sets an explicit override without altering `active_authority_id` or
/// `SidebarRuntimeScope`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigScopeState {
    pub explicit_override: Option<String>,
}

impl ConfigScopeState {
    /// Explicitly target a runtime in instance-scoped configuration surfaces.
    pub fn set_override(&mut self, runtime_id: impl Into<String>) {
        self.explicit_override = Some(runtime_id.into());
    }

    /// Clear any explicit override so configuration surfaces follow the active
    /// sidebar/focal runtime again.
    pub fn clear_override(&mut self) {
        self.explicit_override = None;
    }

    /// Drops the override if it points to a runtime that was just removed.
    pub fn prune_removed_runtime(&mut self, removed_id: &str) {
        if self.explicit_override.as_deref() == Some(removed_id) {
            self.explicit_override = None;
        }
    }

    /// Resolves which runtime an instance-scoped configuration surface should
    /// bind to.
    ///
    /// Precedence:
    /// 1. `explicit_override`, if still registered (or `local`) — preserved
    ///    even while offline so the surface can present the offline fallback
    ///    card ("Connect now" / "Switch to local") instead of silently jumping.
    /// 2. `SidebarRuntimeScope::Single { runtime_id }`, if still registered.
    /// 3. `active_authority_id`, if registered and online (or `local`).
    /// 4. Fallback to [`LOCAL_RUNTIME_ID`].
    pub fn resolve_target_runtime_id<R, O>(
        &self,
        sidebar_scope: &SidebarRuntimeScope,
        active_authority_id: &str,
        is_registered: R,
        is_online: O,
    ) -> String
    where
        R: Fn(&str) -> bool,
        O: Fn(&str) -> bool,
    {
        if let Some(override_id) = self.explicit_override.as_deref()
            && (override_id == LOCAL_RUNTIME_ID || is_registered(override_id))
        {
            return override_id.to_string();
        }

        if let SidebarRuntimeScope::Single { runtime_id } = sidebar_scope
            && (runtime_id == LOCAL_RUNTIME_ID || is_registered(runtime_id))
        {
            return runtime_id.clone();
        }

        if active_authority_id == LOCAL_RUNTIME_ID
            || (is_registered(active_authority_id) && is_online(active_authority_id))
        {
            return active_authority_id.to_string();
        }

        LOCAL_RUNTIME_ID.to_string()
    }
}

/// Runtime filter applied to the cross-instance Usage dashboard.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum UsageRuntimeFilter {
    /// Aggregate usage statistics across all currently online instances
    /// (local + connected remotes).
    #[default]
    All,
    /// Inspect usage for a single instance (`LOCAL_RUNTIME_ID` or a remote id).
    Instance(String),
}

impl UsageRuntimeFilter {
    /// Returns a valid filter after pruning any removed runtime id.
    pub fn resolved<R>(&self, is_registered: R) -> Self
    where
        R: Fn(&str) -> bool,
    {
        match self {
            Self::All => Self::All,
            Self::Instance(id) if id == LOCAL_RUNTIME_ID || is_registered(id) => {
                Self::Instance(id.clone())
            }
            Self::Instance(_) => Self::All,
        }
    }

    pub fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }

    pub fn instance_id(&self) -> Option<&str> {
        match self {
            Self::All => None,
            Self::Instance(id) => Some(id.as_str()),
        }
    }
}

/// Extracts an optional `@host` filter token from a global search query.
///
/// Only whitespace-delimited tokens beginning with `@` followed by at least one
/// non-whitespace character are treated as host filters, so email addresses
/// like `alice@example.com` remain untouched as normal search terms.
///
/// When multiple `@host` tokens appear, the last one wins.
pub fn parse_global_search_host_filter(raw_query: &str) -> (Option<String>, String) {
    let mut host_filter: Option<String> = None;
    let mut remaining: Vec<&str> = Vec::new();

    for token in raw_query.split_whitespace() {
        if let Some(host) = token.strip_prefix('@')
            && !host.is_empty()
        {
            host_filter = Some(host.to_string());
        } else {
            remaining.push(token);
        }
    }

    (host_filter, remaining.join(" "))
}

/// Case-insensitive check for whether a runtime matches a `@host` filter token.
pub fn matches_global_search_host_filter(
    filter: &str,
    runtime_id: &str,
    runtime_name: &str,
    is_local: bool,
) -> bool {
    let needle = filter.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    if runtime_id.to_lowercase().contains(&needle) || runtime_name.to_lowercase().contains(&needle)
    {
        return true;
    }
    if is_local {
        return "local".contains(&needle) || "本机".contains(&needle) || "本地".contains(&needle);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_scope_override_beats_sidebar_and_preserves_offline_target() {
        let mut state = ConfigScopeState::default();
        state.set_override("rt-gpu");

        // Even when sidebar is in All mode and rt-gpu is offline, explicit
        // override resolves to rt-gpu so the UI can show the offline card.
        let target = state.resolve_target_runtime_id(
            &SidebarRuntimeScope::All,
            LOCAL_RUNTIME_ID,
            |id| id == "rt-gpu",
            |_| false,
        );
        assert_eq!(target, "rt-gpu");

        // Once the runtime is unregistered, it falls back cleanly.
        let fallback = state.resolve_target_runtime_id(
            &SidebarRuntimeScope::All,
            LOCAL_RUNTIME_ID,
            |_| false,
            |_| false,
        );
        assert_eq!(fallback, LOCAL_RUNTIME_ID);
    }

    #[test]
    fn config_scope_without_override_follows_single_or_online_focal_or_local() {
        let state = ConfigScopeState::default();

        // Single scope selects that scope's runtime directly.
        let single = state.resolve_target_runtime_id(
            &SidebarRuntimeScope::Single {
                runtime_id: "rt-mac".to_string(),
            },
            LOCAL_RUNTIME_ID,
            |id| id == "rt-mac",
            |_| false,
        );
        assert_eq!(single, "rt-mac");

        // All scope uses active_authority_id when online.
        let all_online = state.resolve_target_runtime_id(
            &SidebarRuntimeScope::All,
            "rt-mac",
            |id| id == "rt-mac",
            |id| id == "rt-mac",
        );
        assert_eq!(all_online, "rt-mac");

        // All scope falls back to local when focal remote is offline.
        let all_offline = state.resolve_target_runtime_id(
            &SidebarRuntimeScope::Online,
            "rt-mac",
            |id| id == "rt-mac",
            |_| false,
        );
        assert_eq!(all_offline, LOCAL_RUNTIME_ID);
    }

    #[test]
    fn config_scope_prune_removed_runtime_clears_matching_override_only() {
        let mut state = ConfigScopeState::default();
        state.set_override("rt-a");
        state.prune_removed_runtime("rt-b");
        assert_eq!(state.explicit_override.as_deref(), Some("rt-a"));
        state.prune_removed_runtime("rt-a");
        assert_eq!(state.explicit_override, None);
    }

    #[test]
    fn usage_runtime_filter_prunes_unregistered_remote_to_all() {
        let local = UsageRuntimeFilter::Instance(LOCAL_RUNTIME_ID.to_string());
        assert_eq!(local.resolved(|_| false), local);

        let remote = UsageRuntimeFilter::Instance("rt-gpu".to_string());
        assert_eq!(remote.resolved(|id| id == "rt-gpu"), remote);
        assert_eq!(remote.resolved(|_| false), UsageRuntimeFilter::All);
    }

    #[test]
    fn parse_global_search_host_filter_extracts_at_tokens_without_breaking_emails() {
        assert_eq!(
            parse_global_search_host_filter("@gpu refactor auth"),
            (Some("gpu".to_string()), "refactor auth".to_string())
        );
        assert_eq!(
            parse_global_search_host_filter("refactor @mac-mini"),
            (Some("mac-mini".to_string()), "refactor".to_string())
        );
        assert_eq!(
            parse_global_search_host_filter("@本机"),
            (Some("本机".to_string()), String::new())
        );
        assert_eq!(
            parse_global_search_host_filter("alice@example.com bug"),
            (None, "alice@example.com bug".to_string())
        );
        assert_eq!(
            parse_global_search_host_filter("@"),
            (None, "@".to_string())
        );
    }

    #[test]
    fn matches_global_search_host_filter_supports_alias_id_and_local_keywords() {
        assert!(matches_global_search_host_filter(
            "gpu",
            "rt-1",
            "GPU Server",
            false
        ));
        assert!(matches_global_search_host_filter(
            "rt-1",
            "rt-1",
            "GPU Server",
            false
        ));
        assert!(!matches_global_search_host_filter(
            "mac",
            "rt-1",
            "GPU Server",
            false
        ));
        assert!(matches_global_search_host_filter(
            "local",
            LOCAL_RUNTIME_ID,
            "My Workstation",
            true
        ));
        assert!(matches_global_search_host_filter(
            "本机",
            LOCAL_RUNTIME_ID,
            "My Workstation",
            true
        ));
    }
}
