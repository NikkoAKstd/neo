//! Le gate d'activation : décide comment chaque manifest gagnant est traité (port de `gate_manifest`).
//!
//! Ordre, qui compte : désactivation explicite, genres à activation propre (`exclusive`,
//! `model-provider`), chargements automatiques des plugins fournis (`backend` maintenant,
//! `platform` différé), puis l'opt-in `plugins.enabled` (clé de chemin ou nom du manifest), puis la
//! liste de rappel du catalogue pour tout ce qui n'est pas fourni.
//!
//! Écarts : le refus des plugins « relay » hérités et les clés de plugins sortis du cœur
//! (`left_core_migration`) n'existent pas dans neo.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::diag::Level;
use crate::manifest::{manifest_key, Kind, PluginManifest, Source};

pub const IN_BOTH_LISTS: &str =
    "listed in both plugins.enabled and plugins.disabled — disabled wins";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateAction {
    /// Passe d'ordre de dépendance.
    Load,
    /// Enregistré sans être chargé (désactivé, genre à activation propre, non opt-in, rappelé).
    Placeholder,
    LoadNow,
    /// Chargé à la première utilisation (plugins `platform` fournis).
    Defer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestGate {
    pub action: GateAction,
    pub enabled: bool,
    pub error: Option<String>,
    pub log: Option<(Level, String)>,
}

impl ManifestGate {
    fn placeholder(error: Option<String>, level: Level, message: String, enabled: bool) -> Self {
        Self {
            action: GateAction::Placeholder,
            enabled,
            error,
            log: Some((level, message)),
        }
    }
    fn simple(action: GateAction) -> Self {
        Self {
            action,
            enabled: false,
            error: None,
            log: None,
        }
    }
}

/// Liste de rappel (kill list) d'un plugin déjà installé : `Some(raison)` s'il est rappelé.
pub type RemovalCheck<'a> = &'a dyn Fn(&PluginManifest) -> Option<String>;

pub fn gate_manifest(
    manifest: &PluginManifest,
    disabled: &BTreeSet<String>,
    enabled: Option<&BTreeSet<String>>,
    removal: Option<RemovalCheck<'_>>,
) -> ManifestGate {
    let key = manifest_key(manifest);
    let hit = |set: &BTreeSet<String>| set.contains(key) || set.contains(&manifest.name);
    if hit(disabled) {
        if enabled.is_some_and(hit) {
            // Config contradictoire : le disable gagne, mais un saut silencieux en DEBUG cacherait
            // un plugin « chargé nulle part » alors que `plugins.enabled` le liste encore.
            return ManifestGate::placeholder(
                Some(IN_BOTH_LISTS.into()),
                Level::Warning,
                format!(
                    "Plugin '{key}' is listed in both plugins.enabled and plugins.disabled; the disable wins and it will not load — remove it from one of the two lists"
                ),
                false,
            );
        }
        return ManifestGate::placeholder(
            Some("disabled via config".into()),
            Level::Debug,
            format!("Skipping disabled plugin '{key}'"),
            false,
        );
    }
    match manifest.kind {
        Kind::Exclusive => {
            return ManifestGate::placeholder(
                Some("exclusive plugin — activate via <category>.provider config".into()),
                Level::Debug,
                format!("Skipping '{key}' (exclusive, handled by category discovery)"),
                false,
            );
        }
        // Un fournisseur de modèles se charge par sa propre découverte ; un second import ici
        // créerait deux instances et casserait la surcharge « le dernier gagne ».
        Kind::ModelProvider => {
            return ManifestGate::placeholder(
                None,
                Level::Debug,
                format!("Skipping '{key}' (model-provider, handled by providers/ discovery)"),
                true,
            );
        }
        _ => {}
    }
    if manifest.source == Source::Bundled {
        match manifest.kind {
            Kind::Backend => return ManifestGate::simple(GateAction::LoadNow),
            Kind::Platform => return ManifestGate::simple(GateAction::Defer),
            _ => {}
        }
    }
    if !enabled.is_some_and(hit) {
        return ManifestGate::placeholder(
            Some(format!(
                "not enabled in config (run `neo plugins enable {key}` to activate)"
            )),
            Level::Debug,
            format!("Skipping '{key}' (not in plugins.enabled)"),
            false,
        );
    }
    if manifest.source != Source::Bundled {
        // La liste de rappel est appliquée à l'installation ; un plugin rappelé APRÈS ne doit pas
        // continuer à se charger.
        if let Some(reason) = removal.and_then(|f| f(manifest)) {
            return ManifestGate::placeholder(
                Some(reason.clone()),
                Level::Warning,
                format!("Refusing to load plugin '{key}' — {reason}; run `neo plugins remove`"),
                false,
            );
        }
    }
    ManifestGate::simple(GateAction::Load)
}

/// Clés des plugins que le chargeur saute parce que les deux listes les nomment, sous toute écriture
/// qu'il reconnaît (clé de chemin, nom du manifest).
pub fn plugins_in_both_lists(
    winners: &BTreeMap<String, PluginManifest>,
    disabled: &BTreeSet<String>,
    enabled: Option<&BTreeSet<String>>,
) -> Vec<String> {
    winners
        .iter()
        .filter(|(_, m)| {
            gate_manifest(m, disabled, enabled, None).error.as_deref() == Some(IN_BOTH_LISTS)
        })
        .map(|(k, _)| k.clone())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Enabled,
    Disabled,
    NotEnabled,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Enabled => "enabled",
            Status::Disabled => "disabled",
            Status::NotEnabled => "not enabled",
        }
    }
}

/// Un plugin est-il actif sans entrée dans `plugins.enabled` ? Les paquets portables n'ont pas de
/// genre : jamais. Fournis : `backend`, `platform`, `model-provider`. Un fournisseur de modèles
/// utilisateur seulement là où la découverte des fournisseurs l'importe : un enfant plat de
/// `plugins/` qui déclare EXACTEMENT `kind: model-provider`, ou un enfant de `plugins/model-providers/`
/// dont le genre est `model-provider`.
pub fn default_on(m: &PluginManifest, user_root: &Path) -> bool {
    let Some(path) = m.path.as_deref().filter(|p| p.is_dir()) else {
        return false;
    };
    if m.portable {
        return false;
    }
    if m.source != Source::Bundled {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let parent = path.parent();
        if name.starts_with(['_', '.']) {
            return false;
        }
        let flat = parent == Some(user_root);
        if !flat && parent != Some(user_root.join("model-providers").as_path()) {
            return false;
        }
        if flat {
            return m.kind_declared.as_deref() == Some("model-provider");
        }
    }
    let kind = m
        .kind_declared
        .as_deref()
        .map(|k| k.trim().to_lowercase())
        .unwrap_or_else(|| "standalone".into());
    kind == "model-provider"
        || (m.source == Source::Bundled && matches!(kind.as_str(), "backend" | "platform"))
}

/// Statut affiché, aligné sur le gate : un disable explicite gagne, puis la liste d'autorisation, puis
/// les activations sans entrée (`active` : fournisseurs choisis par `<catégorie>.provider`).
pub fn plugin_status(
    m: &PluginManifest,
    enabled: &BTreeSet<String>,
    disabled: &BTreeSet<String>,
    active: &BTreeSet<String>,
    user_root: &Path,
) -> Status {
    let hit = |s: &BTreeSet<String>| s.contains(&m.name) || s.contains(&m.key);
    if hit(disabled) {
        Status::Disabled
    } else if hit(enabled) || hit(active) || default_on(m, user_root) {
        Status::Enabled
    } else {
        Status::NotEnabled
    }
}
