//! Erreurs d'installation : une classe d'échec fermée (pour que les surfaces décident sans lire le texte) et
//! un message affichable. Jamais d'identifiant d'URL ni de secret dans le message.

use std::fmt;

use crate::scan::ScanOutcome;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureClass {
    InvalidSource,
    CloneFailed,
    GitMissing,
    ManifestInvalid,
    Incompatible,
    AlreadyInstalled,
    Permission,
    /// Lien symbolique, fichier spécial, arbre trop gros : l'arbre cloné n'est pas publiable.
    TreeRefused,
    ScanBlocked,
    Removed,
    Filesystem,
    Other,
}

#[derive(Debug, Clone)]
pub struct InstallError {
    pub class: FailureClass,
    pub message: String,
    /// Verdict et constats du scan quand `class == ScanBlocked`.
    pub scan: Option<ScanOutcome>,
}

impl InstallError {
    pub fn new(class: FailureClass, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
            scan: None,
        }
    }
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for InstallError {}
