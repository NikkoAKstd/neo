//! Skill / MCP activation overrides and the discovered MCP tool cache
//! (tables `extension_state` and `mcp_tool_cache`).

use crate::sessions::now_ms;
use crate::sql::{params, OptionalExtension};
use crate::{Result, Store, StoreError};
use std::collections::BTreeMap;

/// Most override rows kept per [`ExtKind`].
pub const MAX_EXTENSION_STATES: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtKind {
    Skill,
    Mcp,
}

impl ExtKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::Mcp => "mcp",
        }
    }
}

/// The recorded override wins over the configured default.
pub fn effective_enabled(default: bool, override_: Option<bool>) -> bool {
    override_.unwrap_or(default)
}

/// A skill's recorded override: `profile` is `""` for the global one.
pub type ScopedOverrides = BTreeMap<(String, String), bool>;

/// The state of an item for `profile`: the profile's own override, else the global one, else `default`.
pub fn effective_scoped(default: bool, global: Option<bool>, profile: Option<bool>) -> bool {
    profile.or(global).unwrap_or(default)
}

impl Store {
    /// Global override (`profile = ''`): what applies to every profile that has no row of its own.
    pub async fn set_extension_enabled(
        &self,
        kind: ExtKind,
        name: &str,
        enabled: bool,
    ) -> Result<()> {
        self.set_extension_enabled_for(kind, name, None, enabled)
            .await
    }

    /// Override scoped to `profile` (`None`: global).
    pub async fn set_extension_enabled_for(
        &self,
        kind: ExtKind,
        name: &str,
        profile: Option<&str>,
        enabled: bool,
    ) -> Result<()> {
        let name = name.to_owned();
        let profile = profile.unwrap_or("").to_owned();
        self.write(move |conn| {
            let tx = conn.transaction()?;
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM extension_state WHERE kind = ?1 AND name = ?2 AND profile = ?3)",
                params![kind.as_str(), name, profile],
                |r| r.get(0),
            )?;
            if !exists {
                let n: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM extension_state WHERE kind = ?1",
                    [kind.as_str()],
                    |r| r.get(0),
                )?;
                if n as usize >= MAX_EXTENSION_STATES {
                    return Err(StoreError::Conflict("too many extension states".into()));
                }
            }
            tx.execute(
                "INSERT INTO extension_state (kind, name, profile, enabled, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT (kind, name, profile) DO UPDATE SET \
                 enabled = excluded.enabled, updated_at = excluded.updated_at",
                params![kind.as_str(), name, profile, enabled, now_ms()],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    /// Global overrides only (what MCP servers use).
    pub async fn extension_overrides(&self, kind: ExtKind) -> Result<BTreeMap<String, bool>> {
        self.read(move |conn| {
            let mut st = conn.prepare(
                "SELECT name, enabled FROM extension_state WHERE kind = ?1 AND profile = ''",
            )?;
            let rows = st.query_map([kind.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Every override, keyed by `(profile, name)` (`profile` is `""` for the global ones).
    pub async fn extension_overrides_scoped(&self, kind: ExtKind) -> Result<ScopedOverrides> {
        self.read(move |conn| {
            let mut st =
                conn.prepare("SELECT profile, name, enabled FROM extension_state WHERE kind = ?1")?;
            let rows =
                st.query_map([kind.as_str()], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?;
            Ok(rows.collect::<crate::sql::Result<_>>()?)
        })
        .await
    }

    /// Removes the global override.
    pub async fn clear_extension(&self, kind: ExtKind, name: &str) -> Result<()> {
        self.clear_extension_for(kind, name, None).await
    }

    /// Removes the override scoped to `profile` (`None`: the global one).
    pub async fn clear_extension_for(
        &self,
        kind: ExtKind,
        name: &str,
        profile: Option<&str>,
    ) -> Result<()> {
        let name = name.to_owned();
        let profile = profile.unwrap_or("").to_owned();
        self.write(move |conn| {
            conn.execute(
                "DELETE FROM extension_state WHERE kind = ?1 AND name = ?2 AND profile = ?3",
                params![kind.as_str(), name, profile],
            )?;
            Ok(())
        })
        .await
    }

    /// Removes every override of `name`, global and per profile (the skill is gone, or reinstalled
    /// disabled: no profile row may keep it enabled).
    pub async fn clear_extension_everywhere(&self, kind: ExtKind, name: &str) -> Result<usize> {
        let name = name.to_owned();
        self.write(move |conn| {
            Ok(conn.execute(
                "DELETE FROM extension_state WHERE kind = ?1 AND name = ?2",
                params![kind.as_str(), name],
            )?)
        })
        .await
    }

    /// Removes every override scoped to `profile` (the profile was deleted). Rows removed.
    pub async fn clear_profile_extensions(&self, profile: &str) -> Result<usize> {
        let profile = profile.to_owned();
        if profile.is_empty() {
            return Ok(0);
        }
        self.write(move |conn| {
            Ok(conn.execute(
                "DELETE FROM extension_state WHERE profile = ?1",
                params![profile],
            )?)
        })
        .await
    }

    /// `(config_hash, tools_json)`, returned as stored: the caller compares
    /// the hash with the server's current one.
    pub async fn mcp_cache_get(&self, server: &str) -> Result<Option<(String, String)>> {
        let server = server.to_owned();
        self.read(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT config_hash, tools_json FROM mcp_tool_cache WHERE server = ?1",
                    [server],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?)
        })
        .await
    }

    pub async fn mcp_cache_put(&self, server: &str, hash: &str, tools_json: &str) -> Result<()> {
        if tools_json.len() > crate::MAX_MESSAGE_BYTES {
            return Err(StoreError::TooLarge {
                size: tools_json.len(),
                max: crate::MAX_MESSAGE_BYTES,
            });
        }
        let (server, hash, tools) = (server.to_owned(), hash.to_owned(), tools_json.to_owned());
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO mcp_tool_cache \
                 (server, config_hash, tools_json, discovered_at) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(server) DO UPDATE SET config_hash = excluded.config_hash, \
                 tools_json = excluded.tools_json, discovered_at = excluded.discovered_at",
                params![server, hash, tools, now_ms()],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn mcp_cache_drop(&self, server: &str) -> Result<()> {
        let server = server.to_owned();
        self.write(move |conn| {
            conn.execute("DELETE FROM mcp_tool_cache WHERE server = ?1", [server])?;
            Ok(())
        })
        .await
    }
}
