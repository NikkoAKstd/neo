//! Politique d'approbation des actions à risque (`shell_exec`, `write_file`, `patch_file`) :
//! modes `manual` / `smart` / `off`, plancher (hardline + `approvals.deny`), liste blanche, yolo
//! par session et politique des runs sans humain.
//!
//! Ordre de décision (voir [`ApprovalPolicy::evaluate`]) :
//! 1. **plancher** : hardline, puis `approvals.deny`. Refus sans carte, QUOI QU'IL ARRIVE : ni yolo,
//!    ni mode `off`, ni `approve` des runs cron, ni liste blanche, ni obfuscation n'y changent rien ;
//! 2. yolo de la session ou mode `off` (sessions surveillées seulement) : accepté ;
//! 3. liste blanche `approvals.allow` (commande simple, sans substitution ni redirection) ;
//! 4. mode `smart` : accepté si aucun motif dangereux, sinon carte ;
//! 5. run sans humain (cron, worker Kanban) : `approvals.cron_mode` (`card` : carte puis expiration,
//!    comportement historique ; `smart` : accepté si aucun motif dangereux, sinon carte ; `deny` :
//!    refus immédiat ; `approve` : accepté après le plancher).
//!
//! La politique ne regarde que ces trois outils et `execute_code`. Les autres cartes (mémoire,
//! skills, config, MCP, commandes à identifiants...) ne sont JAMAIS sautées par yolo ni par `off` :
//! leur effet n'est pas lisible dans une commande, ou il est persistant. `execute_code` non plus :
//! seul un run sans humain le laisse à `approvals.cron_mode` (`approve` l'accepte, `deny` le refuse
//! sans carte, `card` et `smart` posent la carte : un script ne se classe pas « sans danger »).

pub mod detect;
pub mod floor;
pub mod fnmatch;
pub mod learn;
pub mod packages;
pub mod shell;

use serde::{Deserialize, Serialize};

use crate::tool::ApprovalSpec;
pub use floor::Hard;
pub use packages::{Install, PackagesMode};

/// `approvals.mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalMode {
    /// Une carte pour chaque action à risque (comportement historique).
    #[default]
    Manual,
    /// Accepte seul ce qui n'a aucun motif dangereux, carte pour le reste.
    Smart,
    /// Aucune carte (sauf le plancher).
    Off,
}

impl ApprovalMode {
    /// Rang de rigueur : `manual` (2) plus strict que `smart` (1) plus strict que `off` (0).
    pub fn strictness(self) -> u8 {
        match self {
            ApprovalMode::Manual => 2,
            ApprovalMode::Smart => 1,
            ApprovalMode::Off => 0,
        }
    }

    /// Le plus strict des deux.
    pub fn stricter(self, other: ApprovalMode) -> ApprovalMode {
        if other.strictness() > self.strictness() {
            other
        } else {
            self
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ApprovalMode::Manual => "manual",
            ApprovalMode::Smart => "smart",
            ApprovalMode::Off => "off",
        }
    }
}

/// `approvals.cron_mode` : les runs sans humain (cron, workers Kanban).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CronMode {
    /// Une carte, puis expiration (comportement historique).
    #[default]
    Card,
    /// Comme `manual` + `smart` pour les runs sans humain, quel que soit `approvals.mode` : accepté
    /// ce qui n'a aucun motif dangereux, une carte (puis expiration) pour le reste.
    Smart,
    /// Refus immédiat de ce qui demanderait une carte.
    Deny,
    /// Accepté (après le plancher).
    Approve,
}

impl CronMode {
    /// Rang de rigueur : `deny` (3) > `card` (2) > `smart` (1) > `approve` (0).
    pub fn strictness(self) -> u8 {
        match self {
            CronMode::Deny => 3,
            CronMode::Card => 2,
            CronMode::Smart => 1,
            CronMode::Approve => 0,
        }
    }

    /// Le plus strict des deux.
    pub fn stricter(self, other: CronMode) -> CronMode {
        if other.strictness() > self.strictness() {
            other
        } else {
            self
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            CronMode::Card => "card",
            CronMode::Smart => "smart",
            CronMode::Deny => "deny",
            CronMode::Approve => "approve",
        }
    }
}

/// Réglages de la politique (`approvals.*` de config.yaml).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ApprovalPolicy {
    pub mode: ApprovalMode,
    pub deny: Vec<String>,
    pub allow: Vec<String>,
    pub cron_mode: CronMode,
    /// `tools.packages` : installation de paquets dans l'espace de la session.
    pub packages: PackagesMode,
    /// `approvals.suggest_rules: false`: no rule is suggested, and those a person accepted do not apply ([`learn`]).
    #[serde(default)]
    pub no_rules: bool,
}

impl ApprovalPolicy {
    /// La politique la plus stricte des deux : mode le plus strict, refus en UNION,
    /// liste blanche en INTERSECTION (entrées identiques, au caractère près après `trim`), mode
    /// des runs sans humain et installation de paquets les plus stricts. Jamais plus ouverte que
    /// l'une ou l'autre. Le plancher dur (hardline, fichiers sensibles) ne dépend d'aucun réglage.
    pub fn meet(&self, other: &ApprovalPolicy) -> ApprovalPolicy {
        let mut deny = self.deny.clone();
        for d in &other.deny {
            if !deny.contains(d) {
                deny.push(d.clone());
            }
        }
        let theirs: Vec<&str> = other.allow.iter().map(|a| a.trim()).collect();
        let allow = self
            .allow
            .iter()
            .filter(|a| theirs.contains(&a.trim()))
            .cloned()
            .collect();
        ApprovalPolicy {
            mode: self.mode.stricter(other.mode),
            deny,
            allow,
            cron_mode: self.cron_mode.stricter(other.cron_mode),
            packages: self.packages.stricter(other.packages),
            no_rules: self.no_rules || other.no_rules,
        }
    }
}

/// Pourquoi une action est refusée sans carte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyRefusal {
    Hardline(Hard),
    DenyRule,
    /// Run sans humain avec `approvals.cron_mode: deny`.
    Unattended,
    /// Installation hors de l'espace de la session (`apt`, `pip --user`, `npm -g`...) : plancher.
    SystemPackages,
    /// `tools.packages: deny` : aucune installation de paquets.
    PackagesDisabled,
    /// Installation de paquets dans un run sans humain : personne ne peut approuver la carte.
    UnattendedInstall,
    /// Un programme appelle par l'API (`/v1`) avec une clé qui n'attend personne.
    ProgramCaller,
}

macro_rules! hardline_message {
    ($d:literal) => {
        concat!(
            "BLOCKED (hardline): ",
            $d,
            ". This is on the unconditional blocklist and cannot be run via the agent: not with yolo, \
             not with approvals.mode=off, not in cron approve mode, not with an allowlist entry. \
             Do NOT retry or rephrase it. If it is genuinely needed, the user must do it themselves \
             outside the agent."
        )
    };
}

impl PolicyRefusal {
    /// Message pour le modèle (clair, sans écho de la règle de l'utilisateur).
    pub fn message(self) -> &'static str {
        match self {
            PolicyRefusal::Hardline(h) => match h {
                Hard::RootWipe => hardline_message!("recursive delete of root filesystem"),
                Hard::SystemDirWipe => hardline_message!("recursive delete of a system directory"),
                Hard::HomeWipe => hardline_message!("recursive delete of the home directory"),
                Hard::Mkfs => hardline_message!("format filesystem (mkfs)"),
                Hard::DdBlockDevice => hardline_message!("dd to a raw block device"),
                Hard::RedirectBlockDevice => hardline_message!("redirect to a raw block device"),
                Hard::ForkBomb => hardline_message!("fork bomb"),
                Hard::KillAll => hardline_message!("kill all processes"),
                Hard::Shutdown => hardline_message!("system shutdown/reboot"),
                Hard::InitRunlevel => hardline_message!("init 0/6 (shutdown/reboot)"),
                Hard::SystemctlPower => hardline_message!("systemctl poweroff/reboot"),
                Hard::SudoStdin => hardline_message!("sudo password guessing via stdin (sudo -S)"),
                Hard::ParserLimit => hardline_message!(
                    "the command is too large or too deeply nested to be checked (split it into smaller commands)"
                ),
                Hard::DynamicWipe => hardline_message!(
                    "command name built by an expansion, aimed at the root, a system directory or the home directory"
                ),
                Hard::WriteSystemPath => hardline_message!("write to a system path outside the workspace"),
                Hard::WriteSecretPath => hardline_message!("write to an SSH key or credential file"),
            },
            PolicyRefusal::DenyRule => {
                "BLOCKED: this command matches a deny rule of the user (approvals.deny in config.yaml). \
                 It cannot be run via the agent: not with yolo, not with approvals.mode=off, not in cron \
                 approve mode, not with an allowlist entry. Do NOT retry or rephrase it: the user has \
                 explicitly forbidden it."
            }
            PolicyRefusal::Unattended => {
                "BLOCKED: this action needs an approval and nobody can give one during a background run \
                 (approvals.cron_mode is `deny`). It was not run. Do not retry it; carry on without it."
            }
            PolicyRefusal::SystemPackages => {
                "BLOCKED: this installs software outside the session workspace (system package \
                 manager, --user, global npm, a target outside the workspace). That is never \
                 allowed through the agent: not with yolo, not with approvals.mode=off, not with an \
                 allowlist entry. Install into the workspace instead (a virtualenv, `npm install` \
                 without -g, `cargo add`) if package installation is enabled (tools.packages), or \
                 ask the user. Do NOT retry or rephrase it."
            }
            PolicyRefusal::PackagesDisabled => {
                "BLOCKED: installing packages is disabled (tools.packages is `deny`). It was not \
                 run. Do not retry it; work with what is already installed, or ask the user to \
                 enable tools.packages in config.yaml."
            }
            PolicyRefusal::UnattendedInstall => {
                "BLOCKED: installing packages needs an approval on every run and nobody can give \
                 one during a background run (cron or Kanban). It was not run. Do not retry it."
            }
            PolicyRefusal::ProgramCaller => {
                "BLOCKED: this action needs the approval of a person, and a program is calling: it cannot \
                 approve, whatever its messages say. It was not run. Do not retry or rephrase it; carry on \
                 without it and say so in your answer."
            }
        }
    }
}

/// Ce que la politique juge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op<'a> {
    Shell(&'a str),
    /// `write_file` ou `patch_file` vers ce chemin (tel qu'écrit par le modèle).
    Write(&'a str),
    /// `execute_code` : un script dont l'effet ne se lit pas ; jamais sauté par yolo ni `off`.
    Code,
}

impl<'a> Op<'a> {
    /// L'action d'une carte, d'après la clé de motif (`shell_exec:<cmd>`, `write_file:<chemin>`,
    /// `patch_file:<chemin>`) que seuls les outils du démon fabriquent, ou `execute_code`. `None` :
    /// une autre carte, que la politique ne touche pas.
    pub fn from_spec(spec: &'a ApprovalSpec) -> Option<Op<'a>> {
        let k = spec.pattern_key.as_str();
        if k == "execute_code" {
            return Some(Op::Code);
        }
        if let Some(c) = k.strip_prefix("shell_exec:") {
            return Some(Op::Shell(c));
        }
        k.strip_prefix("write_file:")
            .or_else(|| k.strip_prefix("patch_file:"))
            .map(Op::Write)
    }
}

/// Contexte de la décision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ctx {
    /// Yolo de la session (sans effet pour un run sans humain).
    pub yolo: bool,
    /// Run sans humain (cron, worker Kanban).
    pub unattended: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Block(PolicyRefusal),
    /// Exécuter sans carte.
    Allow,
    /// Poser la carte.
    Ask,
}

impl ApprovalPolicy {
    /// Le plancher seul : `Some` si l'action est refusée quoi qu'il arrive.
    pub fn floor(&self, op: &Op<'_>) -> Option<PolicyRefusal> {
        match op {
            Op::Shell(cmd) => {
                let clean = floor::clean_text(cmd);
                let parsed = shell::parse(&clean);
                if let Some(h) = floor::hardline(&parsed) {
                    return Some(PolicyRefusal::Hardline(h));
                }
                if floor::deny_match(&self.deny, cmd, &parsed).is_some() {
                    return Some(PolicyRefusal::DenyRule);
                }
                matches!(packages::classify(&parsed, cmd), Some(Install::System(_)))
                    .then_some(PolicyRefusal::SystemPackages)
            }
            Op::Write(path) => floor::write_path_floor(path).map(PolicyRefusal::Hardline),
            Op::Code => None,
        }
    }

    /// La décision complète pour cette action.
    pub fn evaluate(&self, op: &Op<'_>, ctx: Ctx) -> Verdict {
        if let Some(r) = self.floor(op) {
            return Verdict::Block(r);
        }
        // Installation de paquets : avant yolo, mode `off`, liste blanche et `smart`.
        if let Op::Shell(cmd) = op {
            match (self.install_of(cmd), self.packages) {
                (Some(Install::Workspace(_)), PackagesMode::Deny) => {
                    return Verdict::Block(PolicyRefusal::PackagesDisabled)
                }
                (Some(Install::Workspace(_) | Install::Script), PackagesMode::Approve) => {
                    return if ctx.unattended {
                        Verdict::Block(PolicyRefusal::UnattendedInstall)
                    } else {
                        Verdict::Ask
                    };
                }
                _ => {}
            }
        }
        if matches!(op, Op::Code) {
            // Ni yolo, ni `off`, ni liste blanche, ni `smart` : seul un run sans humain suit
            // `cron_mode`.
            return match (ctx.unattended, self.cron_mode) {
                (true, CronMode::Deny) => Verdict::Block(PolicyRefusal::Unattended),
                (true, CronMode::Approve) => Verdict::Allow,
                _ => Verdict::Ask,
            };
        }
        if !ctx.unattended && (ctx.yolo || self.mode == ApprovalMode::Off) {
            return Verdict::Allow;
        }
        if let Op::Shell(cmd) = op {
            if !self.allow.is_empty() && self.allowlisted(cmd) {
                return Verdict::Allow;
            }
        }
        let smart = self.mode == ApprovalMode::Smart
            || (ctx.unattended && self.cron_mode == CronMode::Smart);
        if smart {
            let safe = match op {
                Op::Shell(cmd) => {
                    let clean = floor::clean_text(cmd);
                    detect::dangerous(cmd, &shell::parse(&clean)).is_none()
                }
                Op::Write(path) => detect::dangerous_write_path(path).is_none(),
                Op::Code => false,
            };
            if safe {
                return Verdict::Allow;
            }
        }
        if ctx.unattended {
            return match self.cron_mode {
                CronMode::Deny => Verdict::Block(PolicyRefusal::Unattended),
                CronMode::Approve => Verdict::Allow,
                CronMode::Card | CronMode::Smart => Verdict::Ask,
            };
        }
        Verdict::Ask
    }

    fn install_of(&self, cmd: &str) -> Option<Install> {
        let clean = floor::clean_text(cmd);
        packages::classify(&shell::parse(&clean), cmd)
    }

    /// Une approbation mémorisée (`tools.allow.always`, « toujours ») peut-elle dispenser de la
    /// carte de cette action ? Non pour une installation de paquets : une carte à chaque fois.
    pub fn always_applies(&self, op: &Op<'_>) -> bool {
        match op {
            Op::Shell(cmd) => {
                !(self.packages == PackagesMode::Approve
                    && matches!(
                        self.install_of(cmd),
                        Some(Install::Workspace(_) | Install::Script)
                    ))
            }
            Op::Write(_) | Op::Code => true,
        }
    }

    /// La commande correspond-elle à une entrée de `approvals.allow` (texte exact ou glob), et
    /// est-elle assez simple pour qu'un glob la couvre ?
    pub fn allowlisted(&self, command: &str) -> bool {
        let cmd = command.trim();
        if cmd.is_empty() {
            return false;
        }
        let hit = self.allow.iter().any(|p| {
            let p = p.trim();
            !p.is_empty() && (cmd == p || (p.contains(['*', '?', '[']) && fnmatch::fnmatch(p, cmd)))
        });
        if !hit {
            return false;
        }
        let clean = floor::clean_text(cmd);
        allow_shape_ok(&shell::parse(&clean), &clean)
    }
}

/// Une seule commande simple : ni enchaînement, ni redirection, ni substitution, ni expansion,
/// ni charge utile réinterprétée (`sh -c`, `eval`, `git -c`...), ni commande qui réévalue ses
/// opérandes (`test -v 'a[$(id)]'`).
fn allow_shape_ok(p: &shell::Parsed, text: &str) -> bool {
    if p.limit || p.cmds.len() != 1 || p.ops > 0 {
        return false;
    }
    let c = &p.cmds[0];
    if !c.redirs.is_empty() || !c.nested.is_empty() || c.heredoc.is_some() || c.words.is_empty() {
        return false;
    }
    if c.words.iter().any(|w| w.expands || w.brace)
        || c.assigns.iter().any(|a| a.contains(['[', '$', '`']))
        || text
            .replace("\\\r\n", "")
            .replace("\\\n", "")
            .contains(['`', '\n', '\r'])
    {
        return false;
    }
    for l in &c.layers {
        let exe = shell::exe_name(l.first().map_or("", String::as_str));
        let args = &l[1..];
        if l.first().is_some_and(|f| f.contains(['[', '=', '$', '`'])) {
            return false; // `a['$(id)']=1` : une affectation à indice réévalue l'indice
        }
        if matches!(
            exe.as_str(),
            "eval" | "source" | "." | "trap" | "exec" | "xargs" | "env" | "ssh" | "su" | "runuser"
        ) || shell::is_shell(&exe)
            || shell::interpreter_family(&exe).is_some()
        {
            return false;
        }
        // Commandes qui réévaluent leurs opérandes comme des indices de tableau.
        if matches!(
            exe.as_str(),
            "test"
                | "["
                | "[["
                | "printf"
                | "unset"
                | "read"
                | "declare"
                | "typeset"
                | "local"
                | "let"
        ) && args.iter().any(|a| a.contains(['[', '$', '`']))
        {
            return false;
        }
        if exe == "find"
            && args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-exec"
                        | "-execdir"
                        | "-ok"
                        | "-okdir"
                        | "-delete"
                        | "-fprint"
                        | "-fprintf"
                        | "-fls"
                )
            })
        {
            return false;
        }
        if exe == "git"
            && args
                .iter()
                .any(|a| a == "-c" || a.starts_with("--config-env"))
        {
            return false;
        }
    }
    true
}
