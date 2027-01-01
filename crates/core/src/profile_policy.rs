//! Politique EFFECTIVE d'une session (droits par profil) : ce que la session peut faire,
//! une fois la configuration globale et la surcharge de son profil combinées.
//!
//! Règle unique : une surcharge ne peut être qu'AUSSI stricte ou PLUS stricte que le global. Ce
//! module ne fait que combiner deux politiques déjà valides en gardant, dimension par dimension, la
//! plus stricte ([`EffectivePolicy::meet`]) ; la validation d'une surcharge contre le global (et
//! ses messages d'erreur) est dans `neo_store::profile_policy`.
//!
//! Le plancher dur (hardline, fichiers sensibles, SSRF) n'est PAS un réglage : il ne figure pas
//! ici et s'applique à toute politique.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::approval::{ApprovalMode, ApprovalPolicy, CronMode, PackagesMode};
use crate::netpolicy::{NetMode, NetSettings};
use crate::roots::{RootMode, RootSpec};

/// Une racine accordée à un appel d'outil : nom et mode au plus. Forme de l'argument `hroots` que
/// le serveur envoie au démon (jamais le modèle) ; le démon ne garde que ses propres racines de ce
/// nom, avec le mode le plus strict des deux.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootGrant {
    pub name: String,
    #[serde(default)]
    pub mode: RootMode,
}

/// Ce qu'un profil retire aux hooks d'événements du global (`hooks:` du `config.yaml` racine).
/// Un profil ne peut que RESTREINDRE : jamais ajouter un hook, jamais assouplir (règle « plus
/// strict seulement »). Les hooks `pre_tool_call` (garde-fous) ne peuvent pas être retirés : ce
/// serait assouplir. La valeur par défaut est « aucune restriction » (le global).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HookLimits {
    /// `false` : aucun hook informatif (`post_tool_call`, `turn_end`, `session_*`) pour ce profil
    /// (ses événements ne sont plus envoyés à des commandes).
    pub informative: bool,
    /// `false` : un hook `pre_tool_call` ne peut pas réécrire les arguments (une réécriture est
    /// alors un refus).
    pub allow_modify: bool,
    /// `true` : un hook qui n'a pas pu répondre refuse l'appel, quoi que dise `hooks.on_timeout`.
    pub deny_on_timeout: bool,
    /// Délai d'un hook au plus (secondes) ; `None` : celui du global.
    pub max_timeout_s: Option<u64>,
}

impl Default for HookLimits {
    fn default() -> Self {
        HookLimits {
            informative: true,
            allow_modify: true,
            deny_on_timeout: false,
            max_timeout_s: None,
        }
    }
}

impl HookLimits {
    /// Le plus strict des deux, dimension par dimension.
    pub fn meet(&self, other: &HookLimits) -> HookLimits {
        HookLimits {
            informative: self.informative && other.informative,
            allow_modify: self.allow_modify && other.allow_modify,
            deny_on_timeout: self.deny_on_timeout || other.deny_on_timeout,
            max_timeout_s: match (self.max_timeout_s, other.max_timeout_s) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
        }
    }

    /// Aucune restriction.
    pub fn is_default(&self) -> bool {
        *self == HookLimits::default()
    }
}

/// Une commande à identifiants (`cli_run`) déclarée par un PROFIL (`tools.credentials` de sa
/// `config.yaml`). Même forme que `neo_store::config::CliEntry`, avec son nom. `env` ne contient
/// que des références `${NOM}` : la valeur d'un secret ne figure jamais ici ni dans la politique
/// gelée avec la session ; elle est résolue à chaque appel dans le `.env` partagé.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliDecl {
    pub name: String,
    pub program: String,
    pub env: BTreeMap<String, String>,
    pub allow: Vec<Vec<String>>,
    pub deny: Vec<String>,
    #[serde(default)]
    pub read: Vec<Vec<String>>,
    #[serde(default)]
    pub deny_write: Vec<String>,
    pub timeout_s: u64,
}

/// La politique d'une session, gelée avec elle.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EffectivePolicy {
    /// `approvals.*` et `tools.packages`.
    pub approvals: ApprovalPolicy,
    /// Racines de dossiers offertes (sous-ensemble des racines globales).
    pub roots: Vec<RootSpec>,
    /// Vrai quand la liste ci-dessus est plus étroite que celle du global (surcharge de profil ou
    /// politique de repli) : le serveur envoie alors `hroots` au démon à chaque appel.
    pub roots_restricted: bool,
    /// `tools.network`.
    pub network: NetSettings,
    /// Une surcharge de profil s'applique : une approbation « toujours » donnée ailleurs ne
    /// dispense pas ses cartes.
    pub overridden: bool,
    /// Les modèles déclarés (alias de `models`) que la session peut utiliser, y compris en secours,
    /// par routage et par `config.set model` : `None` = tous ceux du global. `Some([])` : aucun
    /// (politique de repli).
    pub allowed_models: Option<Vec<String>>,
    /// Restrictions des hooks d'événements.
    pub hooks: HookLimits,
    /// Commandes à identifiants du profil (`cli_run`). `None` : celles du global (superposition :
    /// une section absente reprend le global). `Some(liste)` REMPLACE celles du global, sans
    /// fusion ; `Some([])` : aucune commande. Seule exception à « jamais plus ouvert que le
    /// global » : un profil peut avoir des commandes que le global n'a pas (voir
    /// `docs/fr/contributing/security/threat-model-profiles.md`).
    pub credentials: Option<Vec<CliDecl>>,
}

impl EffectivePolicy {
    /// La politique globale, sans surcharge.
    pub fn global(approvals: ApprovalPolicy, roots: Vec<RootSpec>, network: NetSettings) -> Self {
        EffectivePolicy {
            approvals,
            roots,
            roots_restricted: false,
            network,
            overridden: false,
            allowed_models: None,
            hooks: HookLimits::default(),
            credentials: None,
        }
    }

    /// Politique de repli quand celle d'un profil ne peut pas être établie (fichier invalide) : le
    /// plus strict possible, sauf le mode d'approbation (`manual` : une carte, pas un refus muet).
    pub fn deny_all() -> Self {
        EffectivePolicy {
            approvals: ApprovalPolicy {
                mode: ApprovalMode::Manual,
                deny: Vec::new(),
                allow: Vec::new(),
                cron_mode: CronMode::Deny,
                packages: PackagesMode::Deny,
                no_rules: true,
            },
            roots: Vec::new(),
            roots_restricted: true,
            network: NetSettings {
                mode: NetMode::Deny,
                allow: Vec::new(),
                ..Default::default()
            },
            overridden: true,
            // Fermé : si la liste du profil est la chose illisible, elle ne doit pas disparaître.
            allowed_models: Some(Vec::new()),
            hooks: HookLimits {
                informative: false,
                allow_modify: false,
                deny_on_timeout: true,
                max_timeout_s: None,
            },
            // Fermé : aucune commande à identifiants si le profil est illisible.
            credentials: Some(Vec::new()),
        }
    }

    /// La plus stricte des deux, dimension par dimension. Racines : intersection par nom, chemin
    /// identique exigé, mode `ro` l'emporte. Réseau : [`NetSettings::meet`].
    pub fn meet(&self, other: &EffectivePolicy) -> EffectivePolicy {
        let roots: Vec<RootSpec> = self
            .roots
            .iter()
            .filter_map(|a| {
                other
                    .roots
                    .iter()
                    .find(|b| b.name == a.name && b.path == a.path)
                    .map(|b| RootSpec {
                        name: a.name.clone(),
                        path: a.path.clone(),
                        mode: a.mode.min(b.mode),
                    })
            })
            .collect();
        let restricted = self.roots_restricted
            || other.roots_restricted
            || roots.len() != self.roots.len()
            || roots.len() != other.roots.len()
            || roots.iter().zip(&self.roots).any(|(r, a)| r.mode != a.mode);
        EffectivePolicy {
            approvals: self.approvals.meet(&other.approvals),
            roots,
            roots_restricted: restricted,
            network: self.network.meet(&other.network),
            overridden: self.overridden || other.overridden,
            allowed_models: match (&self.allowed_models, &other.allowed_models) {
                (None, x) | (x, None) => x.clone(),
                (Some(a), Some(b)) => Some(a.iter().filter(|m| b.contains(m)).cloned().collect()),
            },
            hooks: self.hooks.meet(&other.hooks),
            // Les commandes du profil (`other`) remplacent celles du global : ce n'est pas une
            // dimension « plus strict » mais une déclaration propre au profil.
            credentials: other
                .credentials
                .clone()
                .or_else(|| self.credentials.clone()),
        }
    }

    /// Les racines à annoncer au démon avec chaque appel : `None` quand la politique n'est pas plus
    /// étroite que le global (le démon applique alors sa propre liste, comme avant).
    pub fn grants(&self) -> Option<Vec<RootGrant>> {
        self.roots_restricted.then(|| {
            self.roots
                .iter()
                .map(|r| RootGrant {
                    name: r.name.clone(),
                    mode: r.mode,
                })
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str, path: &str, mode: RootMode) -> RootSpec {
        RootSpec {
            name: name.into(),
            path: path.into(),
            mode,
        }
    }

    fn pol(mode: ApprovalMode) -> ApprovalPolicy {
        ApprovalPolicy {
            mode,
            ..ApprovalPolicy::default()
        }
    }

    #[test]
    fn mode_meet_is_the_stricter_in_both_directions() {
        use ApprovalMode::*;
        for (a, b, want) in [
            (Manual, Smart, Manual),
            (Smart, Manual, Manual),
            (Smart, Off, Smart),
            (Off, Smart, Smart),
            (Off, Off, Off),
            (Manual, Off, Manual),
        ] {
            assert_eq!(pol(a).meet(&pol(b)).mode, want, "{a:?} {b:?}");
        }
    }

    #[test]
    fn upstream_the_stricter_of_the_room_and_the_routed_profile_mode() {
        // test_hosted_room_execution_policy.py::test_profile_routed_child_takes_the_stricter_of_room_and_own_approval_mode
        // (3 paramètres) et test_room_policy_overrides_broader_live_approval_config (manual contre off).
        use ApprovalMode::*;
        for (room, routed, expected) in [
            (Smart, Manual, Manual),
            (Manual, Off, Manual),
            (Smart, Smart, Smart),
        ] {
            assert_eq!(pol(room).meet(&pol(routed)).mode, expected);
            assert_eq!(pol(routed).meet(&pol(room)).mode, expected);
        }
    }

    #[test]
    fn deny_is_a_union_and_allow_an_intersection() {
        let a = ApprovalPolicy {
            deny: vec!["rm *".into(), "git push*".into()],
            allow: vec!["cargo *".into(), "ls".into()],
            ..ApprovalPolicy::default()
        };
        let b = ApprovalPolicy {
            deny: vec!["git push*".into(), "curl *".into()],
            allow: vec!["ls".into(), "make".into()],
            ..ApprovalPolicy::default()
        };
        let m = a.meet(&b);
        assert_eq!(m.deny, vec!["rm *", "git push*", "curl *"]);
        assert_eq!(m.allow, vec!["ls"]);
        // Une liste vide d'un côté vide tout.
        let none = ApprovalPolicy::default();
        assert!(a.meet(&none).allow.is_empty());
        assert!(none.meet(&a).allow.is_empty());
    }

    #[test]
    fn cron_mode_and_packages_meet_to_the_stricter() {
        let loose = ApprovalPolicy {
            cron_mode: CronMode::Approve,
            packages: PackagesMode::Approve,
            ..ApprovalPolicy::default()
        };
        let tight = ApprovalPolicy {
            cron_mode: CronMode::Deny,
            packages: PackagesMode::Deny,
            ..ApprovalPolicy::default()
        };
        for m in [loose.meet(&tight), tight.meet(&loose)] {
            assert_eq!(m.cron_mode, CronMode::Deny);
            assert_eq!(m.packages, PackagesMode::Deny);
        }
        assert_eq!(loose.meet(&loose).cron_mode, CronMode::Approve);
        let card = ApprovalPolicy::default();
        assert_eq!(loose.meet(&card).cron_mode, CronMode::Card);
    }

    #[test]
    fn roots_meet_is_an_intersection_with_the_stricter_mode() {
        let a = EffectivePolicy::global(
            ApprovalPolicy::default(),
            vec![
                root("docs", "/srv/docs", RootMode::Rw),
                root("data", "/srv/data", RootMode::Ro),
            ],
            NetSettings::default(),
        );
        let b = EffectivePolicy {
            roots: vec![
                root("docs", "/srv/docs", RootMode::Ro),
                root("other", "/srv/other", RootMode::Rw),
                // Même nom, autre chemin : pas la même racine.
                root("data", "/srv/data2", RootMode::Rw),
            ],
            roots_restricted: true,
            ..EffectivePolicy::default()
        };
        let m = a.meet(&b);
        assert_eq!(m.roots, vec![root("docs", "/srv/docs", RootMode::Ro)]);
        assert!(m.roots_restricted);
        let grants = m.grants().unwrap();
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].mode, RootMode::Ro);
    }

    #[test]
    fn two_unrestricted_equal_policies_stay_unrestricted() {
        let g = EffectivePolicy::global(
            ApprovalPolicy::default(),
            vec![root("docs", "/srv/docs", RootMode::Rw)],
            NetSettings::default(),
        );
        let m = g.meet(&g);
        assert!(!m.roots_restricted);
        assert!(m.grants().is_none());
    }

    #[test]
    fn network_meet_is_the_stricter() {
        let open = EffectivePolicy::default();
        let list = EffectivePolicy {
            network: NetSettings {
                mode: NetMode::Allowlist,
                allow: vec!["pypi.org".into()],
                ..Default::default()
            },
            ..EffectivePolicy::default()
        };
        assert_eq!(open.meet(&list).network.mode, NetMode::Allowlist);
        let deny = EffectivePolicy::deny_all();
        assert_eq!(list.meet(&deny).network.mode, NetMode::Deny);
        assert!(open.meet(&deny).roots_restricted);
    }

    #[test]
    fn the_fallback_is_the_strictest_and_round_trips() {
        let d = EffectivePolicy::deny_all();
        assert_eq!(d.approvals.mode, ApprovalMode::Manual);
        assert_eq!(d.approvals.cron_mode, CronMode::Deny);
        assert!(d.grants().unwrap().is_empty());
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(serde_json::from_str::<EffectivePolicy>(&json).unwrap(), d);
    }
}
