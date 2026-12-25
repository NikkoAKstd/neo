//! Interface d'analyse d'un arbre de plugin avant publication. L'analyseur complet de plugins
//! (`plugin-guard-v12`) n'est pas porté ; la CLI branche le scanner du hub de skills derrière cette interface.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanVerdict {
    Safe,
    /// Constats à faire valider par un humain (`--force` ou question).
    Caution,
    /// Jamais installé, même avec `--force`.
    Dangerous,
}

impl ScanVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            ScanVerdict::Safe => "safe",
            ScanVerdict::Caution => "caution",
            ScanVerdict::Dangerous => "dangerous",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanFinding {
    pub pattern_id: String,
    pub severity: String,
    pub file: String,
    pub line: u32,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanOutcome {
    pub verdict: ScanVerdict,
    pub findings: Vec<ScanFinding>,
}

/// Analyse l'arbre complet : `(chemin relatif en '/', contenu)`.
pub trait TreeScanner {
    fn scan(&self, files: &[(String, Vec<u8>)]) -> ScanOutcome;
}
