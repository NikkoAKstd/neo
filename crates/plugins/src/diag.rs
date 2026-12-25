//! Diagnostics : le « warn, never fail » d'upstream, sous forme de valeurs retournées.

/// Gravité d'un diagnostic (niveaux du journal d'upstream utilisés par le chargeur).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub level: Level,
    pub message: String,
}

/// Collecte ordonnée de diagnostics, passée en `&mut` aux fonctions de lecture.
#[derive(Debug, Clone, Default)]
pub struct Diagnostics {
    items: Vec<Diagnostic>,
}

impl Diagnostics {
    pub fn push(&mut self, level: Level, message: impl Into<String>) {
        self.items.push(Diagnostic {
            level,
            message: message.into(),
        });
    }
    pub fn warn(&mut self, message: impl Into<String>) {
        self.push(Level::Warning, message);
    }
    pub fn info(&mut self, message: impl Into<String>) {
        self.push(Level::Info, message);
    }
    pub fn debug(&mut self, message: impl Into<String>) {
        self.push(Level::Debug, message);
    }
    pub fn iter(&self) -> impl Iterator<Item = &Diagnostic> {
        self.items.iter()
    }
    pub fn warnings(&self) -> impl Iterator<Item = &Diagnostic> {
        self.items.iter().filter(|d| d.level == Level::Warning)
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    /// Vrai si un diagnostic du niveau donné contient `needle`.
    pub fn contains_at(&self, level: Level, needle: &str) -> bool {
        self.items
            .iter()
            .any(|d| d.level == level && d.message.contains(needle))
    }
    pub fn extend(&mut self, other: Diagnostics) {
        self.items.extend(other.items);
    }
}
