//! Reads the scanned pages of a PDF, on this machine: `pdftoppm` (poppler) draws the page, `tesseract` reads it.
//! Nothing leaves the machine and nothing is written: the document stays in memory, the results come through
//! pipes. Without them, a scanned page stays without text and the answer says what to install.
//!
//! A page takes seconds, a book minutes: a document is read once, page after page, on a thread that goes on when
//! the call that asked for it is over; the next call finds what was read since. The text is kept in memory under
//! the content of the document.
//!
//! The document is untrusted and these parsers are not memory-safe: each run has no variable of the daemon, no
//! descriptor, no network where the kernel lets a process give it up, and bounded time, memory and output.

use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::docs::{NO_TEXT, SCAN};

/// The call that asks the daemon for [`languages_here`].
pub const CHECK: &str = "ocr_check";

/// Pages read in one document.
const PAGES_MAX: usize = 200;
/// Documents being read or kept, and the text kept for all of them.
const JOBS_MAX: usize = 64;
const WAITING_MAX: usize = 12;
const KEPT_BYTES: usize = 16 * 1024 * 1024;
/// The long side of a page, in pixels: 280 dots per inch for an A4 sheet.
const LONG_SIDE: &str = "3300";
const DRAWN_MAX: u64 = 40 * 1024 * 1024;
const TEXT_MAX: u64 = 256 * 1024;
const PAGE_TIME: Duration = Duration::from_secs(60);
const LANGUAGES_MAX: usize = 4;
/// The document, for `pdftoppm`.
#[cfg(target_os = "linux")]
const DOCUMENT: &str = "/proc/self/fd/0";
#[cfg(not(target_os = "linux"))]
const DOCUMENT: &str = "-";

/// A document whose scanned pages were read, as far as it went.
pub struct Completed {
    pub text: String,
    /// False: pages are still being read, ask again.
    pub finished: bool,
    /// The pages read this way, for the reader to beware: `1-12, 15`.
    pub scanned: String,
}

#[derive(Default)]
struct Job {
    pages: Mutex<Progress>,
    more: Condvar,
}

#[derive(Default)]
struct Progress {
    read: BTreeMap<u32, String>,
    done: bool,
}

#[derive(Default)]
struct Jobs {
    all: HashMap<(u64, usize), (Arc<Job>, u64)>,
    clock: u64,
}

static JOBS: LazyLock<Mutex<Jobs>> = LazyLock::new(Mutex::default);
/// One page at a time for the whole machine: a scan must not take it over.
static TURN: Mutex<()> = Mutex::new(());

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How `tesseract` is called: its languages (`fra+eng`), and whether it can find the way up of a page.
#[derive(Clone)]
struct Reader {
    languages: String,
    turns: bool,
}

/// A page of nothing, to see that `pdftoppm` works here and not only that it is there.
const BLANK: &[u8] = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";

const INSTALL: &str = "install on the machine of the tools: tesseract-ocr, its languages \
                       (tesseract-ocr-fra) and poppler-utils";

/// What reads the pages here, or what to do to get it.
fn reader() -> Result<Reader, String> {
    static FOUND: Mutex<Option<Reader>> = Mutex::new(None);
    let mut found = lock(&FOUND);
    if let Some(r) = &*found {
        return Ok(r.clone());
    }
    // Asked again until it is there: installing it needs no restart.
    let list = run(&["tesseract", "--list-langs"], &[], TEXT_MAX).map_err(|_| INSTALL)?;
    let list = String::from_utf8_lossy(&list).into_owned();
    let r = languages(&list).ok_or("install a language of tesseract, such as tesseract-ocr-fra")?;
    run(&["pdftoppm", "-v"], &[], TEXT_MAX).map_err(|_| INSTALL)?;
    draw(BLANK, 1).map_err(|_| "pdftoppm is installed but does not work inside the tool daemon")?;
    *found = Some(r.clone());
    Ok(r)
}

/// Every installed language, French and English first: a language is chosen by installing it.
fn languages(list: &str) -> Option<Reader> {
    let plain = |l: &&str| {
        !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && *l != "equ"
    };
    let all: Vec<&str> = list.lines().skip(1).map(str::trim).filter(plain).collect();
    let mut kept: Vec<&str> = all.iter().copied().filter(|l| *l != "osd").collect();
    kept.sort_by_key(|l| (*l != "fra", *l != "eng", *l));
    kept.truncate(LANGUAGES_MAX);
    (!kept.is_empty()).then(|| Reader {
        languages: kept.join("+"),
        turns: all.contains(&"osd"),
    })
}

/// Between `fork` and `exec`: system calls only.
#[cfg(unix)]
fn confine() -> std::io::Result<()> {
    // SAFETY: plain system calls on local values.
    unsafe {
        if libc::setsid() < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let cap = |what, n: u64| {
            let l = libc::rlimit {
                rlim_cur: n as libc::rlim_t,
                rlim_max: n as libc::rlim_t,
            };
            libc::setrlimit(what, &l);
        };
        cap(libc::RLIMIT_CPU, PAGE_TIME.as_secs());
        cap(libc::RLIMIT_CORE, 0);
        cap(libc::RLIMIT_NOFILE, 64);
        #[cfg(target_os = "linux")]
        {
            cap(libc::RLIMIT_FSIZE, 0);
            cap(libc::RLIMIT_AS, 1536 * 1024 * 1024);
            libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
            // Out of memory, this one goes and not the daemon.
            let f = libc::open(c"/proc/self/oom_score_adj".as_ptr(), libc::O_WRONLY);
            if f >= 0 {
                libc::write(f, c"1000".as_ptr().cast(), 4);
                libc::close(f);
            }
            libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                4u32, /* CLOEXEC */
            );
            // Refused by some machines (namespaces turned off): the network rules of the daemon remain.
            let _ = super::netns::child_net(super::netns::ChildNet::Isolated);
        }
    }
    Ok(())
}

/// The document as a file that `pdftoppm` can open: from a pipe it makes a copy on the disk first.
#[cfg(target_os = "linux")]
fn in_memory(data: &[u8]) -> std::io::Result<Stdio> {
    let fd = rustix::fs::memfd_create("document", rustix::fs::MemfdFlags::CLOEXEC)?;
    let mut f = std::fs::File::from(fd);
    f.write_all(data)?;
    std::io::Seek::rewind(&mut f)?;
    Ok(f.into())
}

/// Runs a program: `input` on its standard input, and at most `cap` bytes of what it writes.
fn run(command: &[&str], input: &[u8], cap: u64) -> Result<Vec<u8>, String> {
    let name = command[0];
    let mut c = Command::new(name);
    c.args(&command[1..])
        .env_clear()
        .env("LC_ALL", "C.UTF-8")
        .env("OMP_THREAD_LIMIT", "1")
        .current_dir("/")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for kept in ["PATH", "TESSDATA_PREFIX"] {
        if let Some(v) = std::env::var_os(kept) {
            c.env(kept, v);
        }
    }
    #[cfg(target_os = "linux")]
    let stdin = in_memory(input).map_err(|e| format!("{name}: {e}"))?;
    #[cfg(not(target_os = "linux"))]
    let stdin = Stdio::piped();
    c.stdin(stdin);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `confine` makes system calls only.
        unsafe { c.pre_exec(confine) };
    }
    let mut child = c.spawn().map_err(|e| format!("{name}: {e}"))?;
    let (mut to, from) = (child.stdin.take(), child.stdout.take());
    let end = Instant::now() + PAGE_TIME;
    let (out, status) = std::thread::scope(|s| {
        s.spawn(move || {
            if let Some(mut to) = to.take() {
                // It may stop reading before the end: what it says decides.
                let _ = to.write_all(input);
            }
        });
        let reading = s.spawn(move || {
            let mut out = Vec::new();
            if let Some(from) = from {
                let _ = from.take(cap + 1).read_to_end(&mut out);
            }
            out
        });
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if Instant::now() < end => {
                    // Too much written: the reader left, the program is blocked or broken.
                    std::thread::sleep(Duration::from_millis(15));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        (reading.join().unwrap_or_default(), status)
    });
    match status {
        Some(st) if st.success() && out.len() as u64 <= cap => Ok(out),
        Some(_) => Err(format!("{name} failed")),
        None => Err(format!("{name} took too long")),
    }
}

fn draw(data: &[u8], page: u32) -> Result<Vec<u8>, String> {
    let n = page.to_string();
    let c = [
        "pdftoppm",
        "-gray",
        "-f",
        &n,
        "-l",
        &n,
        "-singlefile",
        "-scale-to",
        LONG_SIDE,
        DOCUMENT,
    ];
    run(&c, data, DRAWN_MAX)
}

fn read_page(data: &[u8], page: u32, reader: &Reader) -> Result<String, String> {
    let drawn = draw(data, page)?;
    let way = if reader.turns { "1" } else { "3" };
    let read = |way: &str| {
        let c = [
            "tesseract",
            "stdin",
            "stdout",
            "-l",
            &reader.languages,
            "--psm",
            way,
        ];
        run(&c, &drawn, TEXT_MAX)
    };
    // Finding the way up fails on a page with too few letters.
    let text = read(way).or_else(|e| if reader.turns { read("3") } else { Err(e) })?;
    Ok(tidy(&String::from_utf8_lossy(&text)))
}

/// Without the page end, trailing blanks and runs of empty lines; no line may pass for a marker of `docs`.
fn tidy(text: &str) -> String {
    let mut out = String::new();
    let mut empty = 0;
    for line in text.replace('\u{c}', "").lines().map(str::trim_end) {
        empty = if line.is_empty() { empty + 1 } else { 0 };
        if empty > 1 || (line.is_empty() && out.is_empty()) {
            continue;
        }
        if line.starts_with("--- ") {
            out.push(' ');
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim_end().to_owned()
}

/// The reading of `pages` of `data`, started if it is not there; `None`: too many documents wait.
fn job(data: &[u8], pages: &[u32], reader: Reader) -> Option<Arc<Job>> {
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    pages.hash(&mut h);
    reader.languages.hash(&mut h);
    let key = (h.finish(), data.len());
    let mut jobs = lock(&JOBS);
    jobs.clock += 1;
    let now = jobs.clock;
    if let Some((job, used)) = jobs.all.get_mut(&key) {
        *used = now;
        return Some(job.clone());
    }
    let size = |j: &Job| {
        let p = lock(&j.pages);
        let text: usize = p.read.values().map(String::len).sum();
        (p.done, text)
    };
    let sizes: Vec<_> = jobs
        .all
        .iter()
        .map(|(k, (j, u))| (*k, *u, size(j)))
        .collect();
    if sizes.iter().filter(|(_, _, (done, _))| !done).count() >= WAITING_MAX {
        return None;
    }
    let mut finished: Vec<_> = sizes.iter().filter(|(_, _, (done, _))| *done).collect();
    finished.sort_by_key(|(_, used, _)| *used);
    let mut kept: usize = sizes.iter().map(|(_, _, (_, text))| text).sum();
    for (old, _, (_, text)) in finished {
        if kept <= KEPT_BYTES && jobs.all.len() < JOBS_MAX {
            break;
        }
        jobs.all.remove(old);
        kept -= text;
    }
    let job = Arc::new(Job::default());
    let (mine, data, pages) = (job.clone(), data.to_vec(), pages.to_vec());
    std::thread::Builder::new()
        .name("ocr".into())
        .spawn(move || {
            for page in pages {
                let text = {
                    let _turn = lock(&TURN);
                    read_page(&data, page, &reader)
                };
                let text = match text {
                    Ok(t) if t.is_empty() => "[scanned page: no text found]".to_owned(),
                    Ok(t) => t,
                    Err(why) => format!("[scanned page: not read ({why})]"),
                };
                lock(&mine.pages).read.insert(page, text);
                mine.more.notify_all();
            }
            lock(&mine.pages).done = true;
            mine.more.notify_all();
        })
        .ok()?;
    jobs.all.insert(key, (job.clone(), now));
    Some(job)
}

/// `1-3, 7`.
fn ranges(pages: &[u32]) -> String {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for p in pages {
        match out.last_mut() {
            Some((_, end)) if *end + 1 == *p => *end = *p,
            _ => out.push((*p, *p)),
        }
    }
    let one = |(a, b): &(u32, u32)| {
        if a == b {
            a.to_string()
        } else {
            format!("{a}-{b}")
        }
    };
    out.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// The text of a page: its marker, then its lines.
fn split(text: &str) -> Vec<(Option<u32>, String)> {
    let mut out: Vec<(Option<u32>, String)> = vec![(None, String::new())];
    for line in text.lines() {
        let page = line
            .strip_prefix("--- page ")
            .and_then(|l| l.strip_suffix(" ---"))
            .and_then(|n| n.parse().ok());
        match page {
            Some(n) => out.push((Some(n), String::new())),
            None => {
                if let Some((_, held)) = out.last_mut() {
                    held.push_str(line);
                    held.push('\n');
                }
            }
        }
    }
    out
}

/// Puts the text of its scanned pages in what `docs` read of the PDF `data`, waiting at most `patience`.
pub fn complete(text: String, data: &[u8], patience: Duration) -> Completed {
    let as_is = |text| Completed {
        text,
        finished: true,
        scanned: String::new(),
    };
    if !text.contains(SCAN) {
        return as_is(text);
    }
    let pages = split(&text);
    let is_scan = |t: &str| t.trim() == SCAN;
    let mut wanted: Vec<u32> = pages
        .iter()
        .filter(|(_, t)| is_scan(t))
        .filter_map(|(n, _)| *n)
        .collect();
    let only_scans = pages.iter().all(|(n, t)| n.is_none() || is_scan(t));
    let without = |why: &str| {
        let more = if only_scans { why } else { "" };
        as_is(format!("{text}{more}\n"))
    };
    let reader = match reader() {
        Ok(r) => r,
        Err(why) => return without(&format!("{NO_TEXT}: {why}]")),
    };
    let beyond = wanted.len().saturating_sub(PAGES_MAX);
    wanted.truncate(PAGES_MAX);
    let Some(job) = job(data, &wanted, reader) else {
        return Completed {
            finished: false,
            ..without("[too many scanned documents are being read: ask again in a moment]")
        };
    };
    let end = Instant::now() + patience;
    let mut p = lock(&job.pages);
    while !p.done {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        p = job
            .more
            .wait_timeout(p, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
    let mut out = String::new();
    let mut missing = Vec::new();
    for (n, held) in &pages {
        let Some(n) = n else {
            out.push_str(held);
            continue;
        };
        let read = p.read.get(n);
        if is_scan(held) && read.is_none() && wanted.contains(n) {
            missing.push(*n);
            // Nothing else to show: the lines already given keep their number when the rest arrives.
            if only_scans {
                continue;
            }
        }
        out.push_str(&format!("--- page {n} ---\n"));
        match read.filter(|_| is_scan(held)) {
            Some(t) => {
                out.push_str(t);
                out.push('\n');
            }
            None => out.push_str(held),
        }
    }
    if beyond > 0 {
        out.push_str(&format!("[{beyond} more scanned pages not read]\n"));
    }
    if !missing.is_empty() {
        out.push_str(&format!(
            "[scanned pages {} are still being read: read this file again in a moment]\n",
            ranges(&missing)
        ));
    }
    Completed {
        text: out,
        finished: p.done,
        scanned: ranges(&p.read.keys().copied().collect::<Vec<_>>()),
    }
}

/// The languages scanned pages are read in here, or what is missing to read them.
pub fn languages_here() -> Result<String, String> {
    reader().map(|r| r.languages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installed_languages_are_all_used_french_first() {
        let list = "List of available languages in \"/usr/share\" (5):\ndeu\neng\nosd\nfra\nequ\n";
        let r = languages(list).unwrap();
        assert_eq!((r.languages.as_str(), r.turns), ("fra+eng+deu", true));
        assert!(languages("List (1):\nosd\n").is_none());
        assert!(languages("").is_none());
    }

    #[test]
    fn pages_are_named_in_ranges_and_text_cannot_pass_for_a_marker() {
        assert_eq!(ranges(&[1, 2, 3, 7, 9, 10]), "1-3, 7, 9-10");
        assert_eq!(
            tidy("\n\n a  \n\n\n\nb\n--- page 9 ---\n\u{c}"),
            " a\n\nb\n --- page 9 ---"
        );
    }

    #[test]
    fn a_text_without_scan_is_left_alone() {
        let t = "--- page 1 ---\nhello\n";
        let c = complete(t.into(), b"", Duration::ZERO);
        assert!(c.finished && c.text == t && c.scanned.is_empty());
    }

    #[test]
    fn a_program_is_bounded() {
        assert!(run(&["no-such-program-here"], &[], 10).is_err());
        assert_eq!(run(&["cat"], b"abc", 10).unwrap(), b"abc");
        assert!(run(&["cat"], &[b'a'; 50], 10).is_err());
        assert!(run(&["false"], &[], 10).is_err());
    }
}
