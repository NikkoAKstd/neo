//! Lecture d'octets bruts : même confinement que `read` (descripteur du répertoire de
//! session, `openat2` BENEATH, aucun lien suivi sur une racine de l'hôte, liste de refus avant
//! toute ouverture, fichiers réguliers à un seul lien), sans décodage de texte. Écrit dans un
//! fichier à part pour ne pas toucher à `linux.rs` : un module enfant voit ses éléments privés.

use super::*;

/// Une tranche d'octets lue.
#[derive(Debug)]
pub struct BytesOut {
    /// Taille du fichier au moment de la lecture.
    pub size: u64,
    pub data: Vec<u8>,
}

impl Workspace {
    /// Lit au plus `len` octets depuis `offset`. `max_size` borne la TAILLE DU FICHIER (pas la
    /// tranche) : un fichier plus grand est refusé avant toute lecture.
    pub fn read_bytes(
        &self,
        path: &str,
        offset: u64,
        len: usize,
        max_size: u64,
    ) -> Result<BytesOut, FsError> {
        let comps = normalize(path)?;
        self.guard(&comps)?;
        let fd = open_beneath_r(
            self.dir.as_fd(),
            &rel_of(&comps),
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY,
            self.resolve(),
        )?;
        let size = check_regular(&fd)?;
        if size > max_size {
            return Err(FsError::InvalidArgument(format!(
                "file too large ({max_size} bytes at most)"
            )));
        }
        if offset >= size {
            return Ok(BytesOut {
                size,
                data: Vec::new(),
            });
        }
        let want = len.min(usize::try_from(size - offset).unwrap_or(usize::MAX));
        let mut buf = vec![0u8; want];
        let got = pread_all(fd.as_fd(), &mut buf, offset)?;
        buf.truncate(got);
        Ok(BytesOut { size, data: buf })
    }

    /// Ce qu'une écriture refuserait avant d'avoir reçu un seul octet : racine en lecture seule,
    /// chemin sensible, chemin qui ne nomme pas un fichier. Le reste (quota, liens, budget) est
    /// jugé à la validation par [`Workspace::write_atomic`].
    pub fn precheck_write(&self, path: &str) -> Result<(), FsError> {
        self.check_writable()?;
        let comps = normalize(path)?;
        self.guard(&comps)?;
        split_last(&comps).map(|_| ())
    }
}
