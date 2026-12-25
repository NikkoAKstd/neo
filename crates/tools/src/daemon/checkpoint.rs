//! Instantanés de fichiers avant écriture et outil `checkpoint`
//! (list, diff, restore).
//!
//! Avant qu'`write_file`, `patch_file` ou un patch multi-fichiers ne remplace un fichier (ou n'en
//! crée un), l'ancienne version est copiée dans le dossier RÉSERVÉ `.neo-checkpoints/` de
//! l'espace de la session : `c<N>.bin` (contenu) et `index.json` (qui, quoi, quand). Les outils de
//! fichiers refusent ce dossier (ni lecture, ni écriture, ni liste) ; une commande `shell_exec`
//! peut le voir (c'est le même espace, de même confiance que les fichiers qu'elle modifie), mais
//! rien de ce qu'elle y écrit ne sort du confinement : `restore` retrouve le chemin dans l'index
//! puis le confine comme n'importe quel chemin d'outil, et compare avec le chemin donné par le
//! modèle (celui de la carte d'approbation).
//!
//! Bornes : au plus `max_n` instantanés et `max_bytes` octets par session (les plus anciens sont
//! supprimés), un fichier plus gros que [`CP_FILE_MAX`] n'est pas sauvegardé (l'écriture continue,
//! le résultat le dit). Pas de git : une copie de fichier suffit, sans dépendance ni processus.

use serde::{Deserialize, Serialize};

use super::workspace::{FsError, Stop, Workspace};

/// Dossier réservé, à la racine de l'espace de la session.
pub const RESERVED_DIR: &str = ".neo-checkpoints";
/// Son nom d'avant le renommage : repris au démarrage du démon, et toujours réservé.
pub const OLD_RESERVED_DIR: &str = ".hermes-checkpoints";
/// Plus gros fichier sauvegardé.
pub const CP_FILE_MAX: u64 = 4 * 1024 * 1024;
/// Entrées d'un index qu'on accepte de relire (un index trafiqué reste borné).
const INDEX_ENTRIES_MAX: usize = 200;
const INDEX_MAX_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// `c<N>`.
    pub id: String,
    /// Chemin tel que les outils le désignent (`a/b.txt`, `@projets/x`).
    pub key: String,
    /// Le fichier existait (faux : l'écriture l'a créé ; restaurer le supprime).
    pub existed: bool,
    pub size: u64,
    /// Secondes depuis l'époque.
    pub at: u64,
    /// L'outil qui allait écrire.
    pub tool: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Store {
    next: u64,
    entries: Vec<Entry>,
}

/// Les bornes de la session (`tools.checkpoints`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CpLimits {
    pub max_n: usize,
    pub max_bytes: u64,
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix('c')
        .is_some_and(|n| !n.is_empty() && n.len() <= 12 && n.bytes().all(|b| b.is_ascii_digit()))
}

fn data_path(id: &str) -> String {
    format!("{RESERVED_DIR}/{id}.bin")
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Store {
    /// Relit l'index de la session ; absent, trop gros ou illisible : un magasin vide (un index
    /// abîmé ne bloque jamais une écriture).
    pub fn load(ws: &Workspace) -> Store {
        let path = format!("{RESERVED_DIR}/index.json");
        let Ok((bytes, _)) = ws.read_whole(&path, INDEX_MAX_BYTES) else {
            return Store::default();
        };
        let mut s: Store = serde_json::from_slice(&bytes).unwrap_or_default();
        s.entries.retain(|e| valid_id(&e.id));
        s.entries.truncate(INDEX_ENTRIES_MAX);
        let top = s
            .entries
            .iter()
            .filter_map(|e| e.id[1..].parse::<u64>().ok())
            .max()
            .unwrap_or(0);
        s.next = s.next.max(top);
        s
    }

    fn save(&self, ws: &Workspace, stop: &Stop) -> Result<(), FsError> {
        let json = serde_json::to_vec(self).map_err(|e| FsError::Io(e.to_string()))?;
        ws.write_atomic(&format!("{RESERVED_DIR}/index.json"), &json, stop)
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id.trim())
    }

    /// Garde l'ancienne version de `key` (`old`, `None` si le fichier n'existe pas encore) avant
    /// qu'elle ne soit remplacée. `Err` : pas sauvegardé (le texte dit pourquoi) ; l'appelant
    /// poursuit l'écriture et l'indique.
    pub fn snapshot(
        &mut self,
        ws: &Workspace,
        key: &str,
        old: Option<&[u8]>,
        tool: &str,
        limits: CpLimits,
        stop: &Stop,
    ) -> Result<String, String> {
        let size = old.map_or(0, |o| o.len() as u64);
        if size > CP_FILE_MAX.min(limits.max_bytes) {
            return Err(format!(
                "the previous version is too large to checkpoint ({size} bytes)"
            ));
        }
        self.next += 1;
        let id = format!("c{}", self.next);
        if let Some(data) = old {
            ws.write_atomic(&data_path(&id), data, stop)
                .map_err(|e| format!("cannot save the checkpoint: {e}"))?;
        }
        self.entries.push(Entry {
            id: id.clone(),
            key: key.to_string(),
            existed: old.is_some(),
            size,
            at: now(),
            tool: tool.to_string(),
        });
        self.prune(ws, limits, stop);
        self.save(ws, stop)
            .map_err(|e| format!("cannot save the checkpoint index: {e}"))?;
        Ok(id)
    }

    /// Supprime les plus anciens jusqu'aux bornes.
    fn prune(&mut self, ws: &Workspace, limits: CpLimits, stop: &Stop) {
        while self.entries.len() > limits.max_n.max(1)
            || (self.entries.len() > 1
                && self.entries.iter().map(|e| e.size).sum::<u64>() > limits.max_bytes)
        {
            let gone = self.entries.remove(0);
            if gone.existed {
                let _ = ws.remove_file(&data_path(&gone.id), stop);
            }
        }
    }

    /// Le contenu d'un instantané (vide si le fichier n'existait pas alors).
    pub fn read(&self, ws: &Workspace, id: &str) -> Result<Vec<u8>, String> {
        let e = self
            .get(id)
            .ok_or_else(|| format!("no checkpoint `{id}`"))?;
        if !e.existed {
            return Ok(Vec::new());
        }
        if !valid_id(&e.id) {
            return Err("invalid checkpoint".to_string());
        }
        ws.read_whole(&data_path(&e.id), CP_FILE_MAX)
            .map(|(d, _)| d)
            .map_err(|e| format!("cannot read the checkpoint: {e}"))
    }

    pub fn list_text(&self) -> String {
        if self.entries.is_empty() {
            return "no checkpoints".to_string();
        }
        let t = now();
        self.entries
            .iter()
            .rev()
            .map(|e| {
                format!(
                    "{} {}s ago {} {} ({} bytes{})",
                    e.id,
                    t.saturating_sub(e.at),
                    super::files::escape_pub(&e.tool),
                    super::files::escape_pub(&e.key),
                    e.size,
                    if e.existed {
                        ""
                    } else {
                        ", file did not exist"
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

// ------------------------------------------------------------------------------------------
// Bifurcation : copie d'un espace de travail tel qu'il était à un instant donné
// ------------------------------------------------------------------------------------------

/// Fichiers qu'une bifurcation copie au plus.
pub const FORK_MAX_FILES: usize = 20_000;
/// Plus gros fichier copié (au-delà : laissé de côté et nommé dans le rapport).
pub const FORK_FILE_MAX: u64 = 16 * 1024 * 1024;
/// Chemins nommés dans le rapport (le reste est compté).
const FORK_NAMED: usize = 20;

/// Ce qu'a fait [`fork`].
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct ForkReport {
    /// Fichiers copiés tels qu'ils sont aujourd'hui.
    pub copied: usize,
    /// Fichiers remis dans l'état d'avant l'instant demandé (grâce aux instantanés).
    pub rewound: usize,
    /// Fichiers créés après l'instant demandé par un outil de fichiers : laissés de côté.
    pub removed: usize,
    /// Copiés tels quels alors qu'ils ont changé après l'instant demandé, sans instantané (écrits
    /// par une commande) : leur état d'alors est inconnu.
    pub uncertain: Vec<String>,
    pub uncertain_total: usize,
    /// Pas copiés (trop gros, illisibles, quota de la destination).
    pub skipped: Vec<String>,
    pub skipped_total: usize,
    /// L'arbre dépasse la profondeur ou le nombre de fichiers copiés.
    pub truncated: bool,
}

fn name(list: &mut Vec<String>, total: &mut usize, item: String) {
    *total += 1;
    if list.len() < FORK_NAMED {
        list.push(item);
    }
}

/// Copie `src` dans `dst` (qui doit être vide), tel que `src` était à l'instant `before` (secondes
/// depuis l'époque ; `None` : tel qu'il est). Les instantanés avant écriture rendent l'état d'alors
/// des fichiers que les outils de fichiers ont écrits depuis ; un fichier changé depuis par une
/// commande n'a pas d'instantané : il est copié tel quel et nommé dans `uncertain`. Le dossier
/// réservé des instantanés n'est pas copié (la bifurcation repart d'un historique vide).
pub fn fork(
    src: &Workspace,
    dst: &Workspace,
    before: Option<u64>,
    stop: &Stop,
) -> Result<ForkReport, String> {
    use super::workspace::EntryKind;
    let fs = |e: FsError| e.to_string();
    if !dst.list("", 1, 1, stop).map_err(fs)?.entries.is_empty() {
        return Err("the destination workspace is not empty".to_string());
    }
    let store = Store::load(src);
    // Pour chaque fichier écrit après `before`, l'instantané le plus ancien depuis : c'est l'état
    // qu'il avait à `before`. Les chemins `@racine/...` ne sont pas dans cet espace.
    let mut back: std::collections::BTreeMap<&str, &Entry> = std::collections::BTreeMap::new();
    if let Some(b) = before {
        for e in store.entries().iter().filter(|e| e.at > b) {
            if !e.key.starts_with('@') {
                back.entry(e.key.as_str()).or_insert(e);
            }
        }
    }
    let listing = src.list("", 8, FORK_MAX_FILES, stop).map_err(fs)?;
    let mut r = ForkReport {
        truncated: listing.truncated,
        ..ForkReport::default()
    };
    let reserved = format!("{RESERVED_DIR}/");
    let mut full = false;
    for entry in listing.entries {
        stop.check().map_err(fs)?;
        let path = entry.path;
        if entry.kind != EntryKind::File
            || path == RESERVED_DIR
            || path.starts_with(&reserved)
            || path.starts_with(&format!("{OLD_RESERVED_DIR}/"))
            || back.contains_key(path.as_str())
        {
            continue;
        }
        if full {
            name(
                &mut r.skipped,
                &mut r.skipped_total,
                format!("{path} (destination full)"),
            );
            continue;
        }
        let (data, stamp) = match src.read_whole(&path, FORK_FILE_MAX) {
            Ok(x) => x,
            Err(e) => {
                name(
                    &mut r.skipped,
                    &mut r.skipped_total,
                    format!("{path} ({e})"),
                );
                continue;
            }
        };
        if let Err(e) = dst.write_atomic(&path, &data, stop) {
            full = matches!(e, FsError::QuotaExceeded { .. });
            name(
                &mut r.skipped,
                &mut r.skipped_total,
                format!("{path} ({e})"),
            );
            continue;
        }
        r.copied += 1;
        if let Some(b) = before {
            if stamp.mtime_ns > i128::from(b) * 1_000_000_000 {
                name(&mut r.uncertain, &mut r.uncertain_total, path);
            }
        }
    }
    for (key, e) in back {
        stop.check().map_err(fs)?;
        if !e.existed {
            r.removed += 1;
            continue;
        }
        let restored = store
            .read(src, &e.id)
            .and_then(|data| dst.write_atomic(key, &data, stop).map_err(fs));
        match restored {
            Ok(()) => r.rewound += 1,
            Err(m) => name(&mut r.skipped, &mut r.skipped_total, format!("{key} ({m})")),
        }
    }
    Ok(r)
}
