//! Limits counted for each person, with a wider one for the whole server, so that one person at their limit never
//! stops another. A new fixed limit says which of the two it counts.
//!
//! The person is the login who asks, or who the conversation belongs to; `""` is the server's own work (team tasks,
//! Oracle) and, in `personal` mode, everybody: the limit of one person is then the limit there always was.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Share of the server's limit from which administrators are warned, in percent.
const WARN_AT: usize = 80;

/// A limit: what is counted, how many one person has, how many the server has for all of them.
#[derive(Debug, Clone, Copy)]
pub struct Limit {
    /// Plural, as said to the person: « devices », « speech calls an hour ».
    pub what: &'static str,
    pub per_person: usize,
    pub server: usize,
}

/// Who filled the limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full {
    pub limit: &'static str,
    pub max: usize,
    /// All people together, not this one alone.
    pub server: bool,
}

impl Full {
    /// The refusal, with whose limit it is, its value and what to do (`advice`, for one's own).
    pub fn message(&self, advice: &str) -> String {
        match self.server {
            false => format!("your limit of {} {} is reached: {advice}", self.max, self.limit),
            true => format!(
                "the server's limit of {} {} for all people together is reached: ask an administrator",
                self.max, self.limit
            ),
        }
    }
}

/// The server's limit is close: said once, until the use goes back down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Near {
    pub limit: &'static str,
    pub used: usize,
    pub max: usize,
}

impl Limit {
    /// Whether one more is allowed to someone who holds `mine` of the `all` held on the server.
    pub fn check(&self, mine: usize, all: usize) -> Result<(), Full> {
        let full = |max, server| Full {
            limit: self.what,
            max,
            server,
        };
        match () {
            _ if mine >= self.per_person => Err(full(self.per_person, false)),
            _ if all >= self.server => Err(full(self.server, true)),
            _ => Ok(()),
        }
    }

    /// The warning due now that `all` are held, `warned` remembering that it was given.
    pub fn near(&self, all: usize, warned: &mut bool) -> Option<Near> {
        let close = all * 100 >= self.server * WARN_AT;
        let due = close && !*warned;
        *warned = close;
        due.then_some(Near {
            limit: self.what,
            used: all,
            max: self.server,
        })
    }
}

/// So many in a sliding window of time.
pub struct Rate {
    limit: Limit,
    span: Duration,
    hits: Mutex<(VecDeque<(Instant, String)>, bool)>,
}

impl Rate {
    pub fn hourly(limit: Limit) -> Rate {
        Rate {
            limit,
            span: Duration::from_secs(3600),
            hits: Mutex::default(),
        }
    }

    pub fn take(&self, who: &str) -> Result<Option<Near>, Full> {
        let now = Instant::now();
        let mut g = self.hits.lock().unwrap_or_else(PoisonError::into_inner);
        let (hits, warned) = &mut *g;
        while hits
            .front()
            .is_some_and(|(t, _)| now.duration_since(*t) >= self.span)
        {
            hits.pop_front();
        }
        let mine = hits.iter().filter(|(_, w)| w == who).count();
        self.limit.check(mine, hits.len())?;
        hits.push_back((now, who.to_owned()));
        Ok(self.limit.near(hits.len(), warned))
    }
}

#[derive(Default)]
struct Holders {
    of: BTreeMap<String, usize>,
    warned: bool,
}

/// So many at once.
#[derive(Clone)]
pub struct Slots {
    limit: Limit,
    held: Arc<Mutex<Holders>>,
}

/// One of the [`Slots`], given back when dropped.
pub struct Slot {
    held: Arc<Mutex<Holders>>,
    who: String,
}

impl Slots {
    pub fn new(limit: Limit) -> Slots {
        Slots {
            limit,
            held: Arc::default(),
        }
    }

    pub fn acquire(&self, who: &str) -> Result<(Slot, Option<Near>), Full> {
        let mut g = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = g.of.get(who).copied().unwrap_or(0);
        let all: usize = g.of.values().sum();
        self.limit.check(mine, all)?;
        *g.of.entry(who.to_owned()).or_default() += 1;
        let near = self.limit.near(all + 1, &mut g.warned);
        let slot = Slot {
            held: self.held.clone(),
            who: who.to_owned(),
        };
        Ok((slot, near))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut g = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = g.of.get_mut(&self.who) {
            *n -= 1;
            if *n == 0 {
                g.of.remove(&self.who);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Limit = Limit {
        what: "things",
        per_person: 4,
        server: 250,
    };

    fn people() -> impl Iterator<Item = String> {
        (0..50).map(|i| format!("p{i}@example.com"))
    }

    #[test]
    fn fifty_people_each_have_their_own_rate_and_the_server_warns_before_it_stops() {
        let rate = Rate::hourly(LIMIT);
        let mut near = 0;
        for who in people() {
            for _ in 0..4 {
                near += usize::from(rate.take(&who).unwrap().is_some());
            }
            let full = rate.take(&who).unwrap_err();
            assert!(!full.server, "{who}: {full:?}");
        }
        assert_eq!((near, rate.take("late").map(|_| ())), (1, Ok(())));
        for _ in 0..49 {
            let _ = rate.take("late");
            let _ = rate.take("later");
        }
        let small = Rate::hourly(Limit { server: 6, ..LIMIT });
        for who in ["a", "b", "c", "d", "e", "f"] {
            small.take(who).unwrap();
        }
        let full = small.take("g").unwrap_err();
        assert!(full.server);
        assert!(full.message("wait").contains("all people together"));
    }

    #[test]
    fn one_person_holding_all_their_slots_stops_nobody_else() {
        let slots = Slots::new(LIMIT);
        let held: Vec<_> = people()
            .flat_map(|who| {
                let mine: Vec<_> = (0..4).map(|_| slots.acquire(&who).unwrap()).collect();
                assert!(slots.acquire(&who).is_err_and(|f| !f.server), "{who}");
                mine
            })
            .collect();
        assert_eq!(held.len(), 200);
        drop(held);
        assert!(slots.acquire("p0@example.com").is_ok());
    }
}
