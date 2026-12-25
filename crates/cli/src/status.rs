//! La ligne d'attente (« thinking… 3s ») : ce que fait Neo quand rien ne s'affiche encore.
//!
//! Une seule ligne sur stderr, réécrite sur place chaque seconde et effacée avant toute autre écriture ; ou
//! une scène de quelques lignes, redessinée en mouvement (le suivi d'une dispersion, voir `fan`). Le
//! terminal est unique, l'état l'est donc aussi : le rendu l'arrête avant d'écrire, une carte (approbation,
//! question) la suspend le temps de la réponse.

use std::io::Write;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Rien ne s'affiche avant ce délai : une réponse rapide ne fait pas clignoter le terminal.
const GRACE: Duration = Duration::from_millis(400);

#[derive(Default)]
struct State {
    /// Le tour qui possède la ligne ; un battement d'un tour précédent ne dessine plus.
    owner: u64,
    show: Option<(Show, Instant)>,
    /// Lignes dessinées, à effacer avant d'écrire autre chose.
    drawn: usize,
    /// Cartes ouvertes : rien ne se dessine sous une question.
    held: usize,
}

/// Une image de scène : l'âge de la scène et la largeur du terminal donnent des lignes déjà habillées,
/// aucune plus large que le terminal.
pub type Scene = Box<dyn Fn(f32, usize) -> Vec<String> + Send>;

enum Show {
    Line(String),
    Scene(Scene),
}

static STATE: Mutex<State> = Mutex::new(State {
    owner: 0,
    show: None,
    drawn: 0,
    held: 0,
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|p| p.into_inner())
}

fn write(text: &str) {
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(text.as_bytes());
    let _ = e.flush();
}

/// Le texte de la ligne, coupé à la largeur du terminal (une ligne repliée ne s'effacerait pas).
pub fn line(label: &str, secs: u64, width: usize) -> String {
    let time = if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    };
    let room = width.saturating_sub(time.len() + 6).max(8);
    format!("  {}… {time}", crate::util::truncate(label, room))
}

/// Ramène le curseur au début de `n` lignes dessinées.
fn back(n: usize) -> String {
    match n {
        0 | 1 => "\r".into(),
        n => format!("\r\x1b[{}A", n - 1),
    }
}

/// Efface ce qui est dessiné, et ne dessine plus rien jusqu'au prochain [`Ticker::show`].
pub fn clear() {
    let mut s = state();
    s.show = None;
    erase(&mut s);
}

fn erase(s: &mut State) {
    let n = std::mem::take(&mut s.drawn);
    if n > 0 {
        write(&format!("{}\x1b[J", back(n)));
    }
}

/// La place est à une carte (approbation, question) : rien ne se dessine tant que la garde vit.
pub struct Hold(());

pub fn hold() -> Hold {
    let mut s = state();
    s.held += 1;
    erase(&mut s);
    Hold(())
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut s = state();
        s.held = s.held.saturating_sub(1);
    }
}

/// Le battement d'un tour ; la ligne disparaît avec lui.
pub struct Ticker {
    owner: u64,
    task: tokio::task::JoinHandle<()>,
}

impl Ticker {
    pub fn start() -> Ticker {
        let owner = {
            let mut s = state();
            s.owner += 1;
            s.owner
        };
        let task = tokio::spawn(async move {
            let mut beat = tokio::time::interval(Duration::from_millis(100));
            let mut last = String::new();
            loop {
                beat.tick().await;
                let mut s = state();
                if s.owner != owner {
                    return;
                }
                if s.held > 0 {
                    continue;
                }
                let Some((show, since)) = &s.show else {
                    last.clear();
                    continue;
                };
                let age = since.elapsed();
                if age < GRACE {
                    continue;
                }
                let width = crossterm::terminal::size().map_or(80, |(w, _)| usize::from(w));
                let lines = match show {
                    Show::Line(l) => {
                        vec![format!("\x1b[2m{}\x1b[0m", line(l, age.as_secs(), width))]
                    }
                    Show::Scene(f) => f(age.as_secs_f32(), width),
                };
                let text = lines.join("\x1b[K\r\n");
                if text != last || s.drawn == 0 {
                    // D'un bloc (mode 2026, ignoré par les terminaux qui ne l'ont pas) : pas d'image à moitié peinte.
                    write(&format!(
                        "\x1b[?2026h{}{text}\x1b[J\x1b[?2026l",
                        back(s.drawn)
                    ));
                    s.drawn = lines.len();
                    last = text;
                }
            }
        });
        Ticker { owner, task }
    }

    /// Ce qui se passe maintenant ; le temps repart de zéro.
    pub fn show(&self, label: &str) {
        let mut s = state();
        if s.owner == self.owner {
            s.show = Some((Show::Line(label.to_owned()), Instant::now()));
        }
    }

    /// Une scène à la place de la ligne ; celle qui en remplace une autre garde son temps.
    pub fn scene(&self, scene: Scene) {
        let mut s = state();
        if s.owner == self.owner {
            let since = match &s.show {
                Some((Show::Scene(_), since)) => *since,
                _ => Instant::now(),
            };
            s.show = Some((Show::Scene(scene), since));
        }
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        self.task.abort();
        clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_fits_the_terminal() {
        assert_eq!(line("thinking", 3, 80), "  thinking… 3s");
        assert_eq!(
            line("running terminal", 75, 80),
            "  running terminal… 1m15s"
        );
        assert!(line(&"x".repeat(200), 3, 40).chars().count() <= 40);
    }
}
