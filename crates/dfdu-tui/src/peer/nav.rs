//! Navigation matching and bounded sampled-hash workers.
use dfdu_peer::{Nav, Verdict};

pub(crate) fn mark(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::HashMatch => "✓",
        Verdict::HashMismatch => "✗",
        Verdict::Pending => "…",
        Verdict::NameOnly => "name",
        Verdict::None => "none",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hash_marks_are_distinct() {
        assert_eq!(mark(Verdict::HashMatch), "✓");
        assert_eq!(mark(Verdict::HashMismatch), "✗");
        assert_eq!(mark(Verdict::Pending), "…");
    }
    #[test]
    fn candidate_panel_is_docked_and_hidden_when_unbound() {
        let master = dfdu_peer::Peer::start(Vec::new()).unwrap();
        let slave = std::sync::Arc::new(dfdu_peer::Peer::start(Vec::new()).unwrap());
        let mut app = crate::app::App::new(
            crate::theme::Theme::builtin(
                crate::theme::BuiltinTheme::Dark,
                crate::theme::ColorLevel::TrueColor,
                None,
            ),
            std::time::Instant::now(),
        );
        app.peer = Some(crate::PeerOptions {
            peer: slave.clone(),
            remote_bin: String::new(),
        });
        app.nav.size = Some(21);
        app.nav.candidates.push(Candidate {
            path: "/backup/photo.bin".into(),
            size: 21,
            mtime: 1234,
        });
        assert_eq!(panel_height(&app, 24), 0);
        master
            .bind(slave.id(), dfdu_peer::DEFAULT_REMOTE_BIN)
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while slave.status().role != dfdu_peer::Role::Slave {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        terminal
            .draw(|f| crate::view::draw(f, &mut app, std::time::Instant::now()))
            .unwrap();
        let dock = app.areas.candidates.unwrap();
        assert!(app.areas.list.bottom() <= dock.y);
        let text: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect();
        for word in ["Candidates", "/backup/photo.bin", "21", "1234", "…"] {
            assert!(text.contains(word), "missing {word}");
        }
        app.nav.seq = 99;
        app.nav.expected = Some("same".into());
        let mut runtime = Runtime::new();
        runtime.generation = 2;
        runtime.complete(
            &mut app,
            (1, "/backup/photo.bin".into(), Some("old".into())),
        );
        assert!(
            app.nav.hashes.is_empty(),
            "obsolete worker generation must be ignored"
        );
        runtime.complete(
            &mut app,
            (2, "/backup/photo.bin".into(), Some("same".into())),
        );
        assert_eq!(app.nav.verdict(&app.nav.candidates[0]), Verdict::HashMatch);
        app.nav.candidates.clear();
        assert_eq!(panel_height(&app, 24), 0);
    }
    #[test]
    fn the_dock_says_loudly_when_the_best_candidate_is_not_exact() {
        let mut app = crate::app::App::new(
            crate::theme::Theme::builtin(
                crate::theme::BuiltinTheme::Dark,
                crate::theme::ColorLevel::TrueColor,
                None,
            ),
            std::time::Instant::now(),
        );
        let render = |app: &crate::app::App| {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 6)).unwrap();
            terminal.draw(|f| draw(f, app, f.area())).unwrap();
            let buffer = terminal.backend().buffer().clone();
            // A near miss gets a thick bright yellow border all round.
            let corner = &buffer[(0, 0)];
            let loud = corner.symbol() == "┏" && corner.fg == ratatui::style::Color::LightYellow;
            let text = buffer
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert_eq!(loud, text.contains("NOT AN EXACT MATCH"), "{text}");
            text
        };
        let path = "/backup/photo.arw";
        app.nav.size = Some(21);
        app.nav.expected = Some("same".into());
        // A different size: only the name matches.
        app.nav.candidates.push(Candidate {
            path: path.into(),
            size: 20,
            mtime: 1,
        });
        assert!(render(&app).contains("NOT AN EXACT MATCH"));
        assert!(app.nav.near_miss(path));
        // The same size, but the sampled hash differs.
        app.nav.candidates[0].size = 21;
        app.nav.hashes.insert(path.into(), Some("other".into()));
        assert!(render(&app).contains("NOT AN EXACT MATCH"));
        assert!(app.nav.near_miss(path));
        // Still hashing: neither verdict yet.
        app.nav.hashes.clear();
        assert!(!render(&app).contains("NOT AN EXACT MATCH"));
        assert!(!app.nav.near_miss(path));
        app.nav.hashes.insert(path.into(), Some("same".into()));
        let text = render(&app);
        assert!(text.contains("exact match"), "{text}");
        assert!(!text.contains("NOT AN EXACT MATCH"));
        assert!(!app.nav.near_miss(path));
        assert!(!app.nav.near_miss("/somewhere/else"));
    }
    /// Same size and sampled content under another name: probably the same file, renamed.
    /// Yellow, but not a near miss, so its preview still shows.
    #[test]
    fn a_renamed_copy_is_flagged_but_still_previewed() {
        let mut app = crate::app::App::new(
            crate::theme::Theme::builtin(
                crate::theme::BuiltinTheme::Dark,
                crate::theme::ColorLevel::TrueColor,
                None,
            ),
            std::time::Instant::now(),
        );
        let path = "/backup/IMG_0001 edited.arw";
        app.nav.name = Some("IMG_0001.arw".into());
        app.nav.size = Some(21);
        app.nav.expected = Some("same".into());
        app.nav.candidates.push(Candidate {
            path: path.into(),
            size: 21,
            mtime: 1,
        });
        app.nav.hashes.insert(path.into(), Some("same".into()));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 6)).unwrap();
        terminal.draw(|f| draw(f, &app, f.area())).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let text: String = buffer.content.iter().map(|c| c.symbol()).collect();
        assert!(text.contains("SAME CONTENT, DIFFERENT NAME"), "{text}");
        assert!(!text.contains("exact match"), "{text}");
        assert_eq!(buffer[(0, 0)].fg, ratatui::style::Color::LightYellow);
        assert!(!app.nav.near_miss(path), "its preview still shows");
        // The same name is the plain exact match.
        app.nav.name = Some("IMG_0001 edited.arw".into());
        terminal.draw(|f| draw(f, &app, f.area())).unwrap();
        let text: String = (terminal.backend().buffer().content.iter())
            .map(|c| c.symbol())
            .collect();
        assert!(
            text.contains("exact match") && !text.contains("DIFFERENT NAME"),
            "{text}"
        );
    }
    #[test]
    fn both_sides_see_how_far_behind_a_slave_is() {
        // The master, from each slave's status.
        let mut s = State::default();
        s.behind("nas/1".into(), 37);
        assert!(s.footer.contains("nas"), "{}", s.footer);
        assert!(s.footer.contains("37 queued"), "{}", s.footer);
        s.behind("nas/1".into(), 0);
        assert!(!s.footer.contains("queued"), "{}", s.footer);
        // The slave, in its dock.
        let mut app = crate::app::App::new(
            crate::theme::Theme::builtin(
                crate::theme::BuiltinTheme::Dark,
                crate::theme::ColorLevel::TrueColor,
                None,
            ),
            std::time::Instant::now(),
        );
        app.nav.candidates.push(Candidate {
            path: "/backup/a".into(),
            size: 1,
            mtime: 1,
        });
        for seq in 1..=12 {
            app.nav.backlog.push(dfdu_peer::Nav {
                seq,
                path: format!("/source/{seq}"),
                name: seq.to_string(),
                kind: dfdu_peer::NavKind::File,
                size: 1,
                mtime: 0,
                parents: Vec::new(),
            });
        }
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 6)).unwrap();
        terminal.draw(|f| draw(f, &app, f.area())).unwrap();
        let text: String = (terminal.backend().buffer().content.iter())
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("12 queued"), "{text}");
    }
    #[test]
    fn a_master_with_several_slaves_lists_where_each_found_it() {
        let master = std::sync::Arc::new(dfdu_peer::Peer::start(Vec::new()).unwrap());
        let nas = dfdu_peer::Peer::start(Vec::new()).unwrap();
        let imac = dfdu_peer::Peer::start(Vec::new()).unwrap();
        for slave in [&nas, &imac] {
            master
                .bind(slave.id(), dfdu_peer::DEFAULT_REMOTE_BIN)
                .unwrap();
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while master.status().peers.len() < 2 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut app =
            crate::app::App::new(crate::theme::Theme::no_color(), std::time::Instant::now());
        app.peer = Some(crate::PeerOptions {
            peer: master.clone(),
            remote_bin: String::new(),
        });
        app.nav.seq = 3;
        let peers = master.status().peers;
        let status = |verdict, best: Option<&str>| dfdu_peer::NavStatus {
            seq: 3,
            best: best.map(Into::into),
            candidates: usize::from(best.is_some()),
            verdict,
            queued: 0,
        };
        app.nav.found(peers[0].clone(), status(Verdict::None, None));
        app.nav.found(
            peers[1].clone(),
            status(Verdict::HashMatch, Some("/tank/a.jpg")),
        );
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        terminal
            .draw(|f| crate::view::draw(f, &mut app, std::time::Instant::now()))
            .unwrap();
        let dock = app.areas.candidates.expect("a dock on the master");
        let text: Vec<String> = (dock.y..dock.bottom())
            .map(|y| {
                (dock.x..dock.right())
                    .map(|x| terminal.backend().buffer()[(x, y)].symbol().to_string())
                    .collect()
            })
            .collect();
        let joined = text.join("\n");
        assert!(joined.contains("Found on"), "{joined}");
        // The match is listed first.
        let hit = text
            .iter()
            .position(|l| l.contains("/tank/a.jpg"))
            .expect(&joined);
        let miss = text.iter().position(|l| l.contains("none")).expect(&joined);
        assert!(hit < miss, "{joined}");
        assert!(
            app.nav.footer.contains('✓') && app.nav.footer.contains(" · "),
            "{}",
            app.nav.footer
        );
    }

    #[test]
    fn completed_scan_rematches_unless_local_selection_moved() {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(tmp.path()).unwrap();
        let seed = root.join("seed");
        let later = root.join("later");
        let final_root = root.join("final");
        for p in [&seed, &later, &final_root] {
            std::fs::create_dir(p).unwrap();
        }
        std::fs::write(seed.join("a"), b"a").unwrap();
        std::fs::write(later.join("wanted"), b"abc").unwrap();
        std::fs::write(final_root.join("future"), b"abcd").unwrap();
        let engine = dfdu_engine::Engine::start(
            dfdu_scan::PortableBackend::default(),
            dfdu_engine::EngineOptions::default(),
        );
        let scan = |path: &std::path::Path| {
            engine.send(dfdu_engine::Command::Scan {
                path: path.into(),
                opts: dfdu_scan::JobOptions::default(),
            });
            assert!(engine.wait_idle(Some(Duration::from_secs(5))).is_idle());
        };
        scan(&seed);
        let master = dfdu_peer::Peer::start(Vec::new()).unwrap();
        let slave = std::sync::Arc::new(dfdu_peer::Peer::start(Vec::new()).unwrap());
        master
            .bind(slave.id(), dfdu_peer::DEFAULT_REMOTE_BIN)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while slave.status().role != dfdu_peer::Role::Slave {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut ui = crate::UiOptions::from_env();
        ui.local = true;
        ui.peer = Some(crate::PeerOptions {
            peer: slave,
            remote_bin: String::new(),
        });
        let app = crate::app::App::with_options(&ui, Instant::now());
        let mut session =
            dfdu_session::Session::over(&engine, app, dfdu_session::SessionOptions::default());
        let _ = session.tick(Instant::now()).unwrap();
        jump(&mut session, &seed.join("a").display().to_string());
        let mut runtime = Runtime::new();
        let nav = |seq, name: &str, size| Nav {
            seq,
            path: format!("/source/{name}"),
            name: name.into(),
            kind: dfdu_peer::NavKind::File,
            size,
            mtime: 0,
            parents: Vec::new(),
        };
        runtime.receive(&mut session, nav(1, "wanted", 3));
        assert!(session.front().nav.candidates.is_empty());
        scan(&later);
        let _ = session.tick(Instant::now()).unwrap();
        runtime.tick(&mut session);
        let _ = session.tick(Instant::now()).unwrap();
        runtime.tick(&mut session);
        let selected = |session: &dfdu_session::Session<'_, _, crate::app::App>| {
            dfdu_session::selected_path::selected(&session.front().session)
                .unwrap()
                .0
                .to_string()
        };
        assert_eq!(
            selected(&session),
            later.join("wanted").display().to_string(),
            "moved={} followed={:?} candidates={:?}",
            runtime.local_moved,
            runtime.followed,
            session.front().nav.candidates
        );
        runtime.receive(&mut session, nav(2, "future", 4));
        jump(&mut session, &seed.join("a").display().to_string());
        let _ = session.tick(Instant::now()).unwrap();
        runtime.tick(&mut session);
        scan(&final_root);
        let _ = session.tick(Instant::now()).unwrap();
        runtime.tick(&mut session);
        assert_eq!(selected(&session), seed.join("a").display().to_string());
        runtime.receive(&mut session, nav(3, "future", 4));
        let _ = session.tick(Instant::now()).unwrap();
        assert_eq!(
            selected(&session),
            final_root.join("future").display().to_string()
        );
        session.shutdown(Duration::ZERO);
    }
    #[test]
    fn master_selection_clears_verified_footer_without_remote_status() {
        master_refresh(false);
    }

    #[test]
    fn master_rescan_refreshes_same_selected_file() {
        master_refresh(true);
    }

    fn master_refresh(rescan: bool) {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(tmp.path()).unwrap();
        let first = root.join("first");
        let second = root.join("second");
        std::fs::write(&first, b"original").unwrap();
        std::fs::write(&second, b"other").unwrap();
        let engine = dfdu_engine::Engine::start(
            dfdu_scan::PortableBackend::default(),
            dfdu_engine::EngineOptions::default(),
        );
        let scan = || {
            engine.send(dfdu_engine::Command::Scan {
                path: root.as_path().into(),
                opts: dfdu_scan::JobOptions::default(),
            });
            assert!(engine.wait_idle(Some(Duration::from_secs(5))).is_idle());
        };
        scan();
        let master = std::sync::Arc::new(dfdu_peer::Peer::start(Vec::new()).unwrap());
        let slave = dfdu_peer::Peer::start(Vec::new()).unwrap();
        master
            .bind(slave.id(), dfdu_peer::DEFAULT_REMOTE_BIN)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while slave.status().role != dfdu_peer::Role::Slave
            || master.status().role != dfdu_peer::Role::Master
        {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut ui = crate::UiOptions::from_env();
        ui.local = true;
        ui.peer = Some(crate::PeerOptions {
            peer: master,
            remote_bin: String::new(),
        });
        let app = crate::app::App::with_options(&ui, Instant::now());
        let mut session = dfdu_session::Session::over(&engine, app, Default::default());
        let _ = session
            .tick(Instant::now() + Duration::from_secs(1))
            .unwrap();
        jump(&mut session, &first.display().to_string());
        let _ = session
            .tick(Instant::now() + Duration::from_secs(1))
            .unwrap();
        session.front_mut().session.select(0);
        let mut runtime = Runtime::new();
        runtime.tick(&mut session);
        let initial_seq = session.front().nav.seq;
        assert!(initial_seq > 0);
        assert!(local_files(session.front()));
        let old = runtime
            .workers
            .results
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        let old_hash = old.2.clone();
        runtime.complete(session.front_mut(), old);
        // The previous sequence was verified. The slave deliberately sends no new status.
        session.front_mut().nav.footer = "✓ 1 first".into();
        if rescan {
            std::fs::write(&first, b"changed source bytes").unwrap();
            let node = engine.read(|m| {
                m.tree.node_ref(
                    dfdu_tree::find_path(&m.tree, &dfdu_tree::HostPath::from(root.as_path()))
                        .unwrap(),
                )
            });
            engine.send(dfdu_engine::Command::Rescan { node });
            assert!(engine.wait_idle(Some(Duration::from_secs(5))).is_idle());
            let _ = session
                .tick(Instant::now() + Duration::from_secs(2))
                .unwrap();
        } else {
            session.front_mut().session.select(1);
        }
        runtime.tick(&mut session);
        assert_eq!(session.front().nav.seq, initial_seq + 1);
        assert!(!session.front().nav.footer.contains('✓'));
        let fresh = runtime
            .workers
            .results
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert_ne!(fresh.2, old_hash);
        runtime.complete(session.front_mut(), fresh);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut nav = None;
        let mut hash_seq = None;
        while nav.is_none() || hash_seq.is_none() {
            assert!(Instant::now() < deadline);
            match slave.events().recv_timeout(Duration::from_secs(1)).unwrap() {
                dfdu_peer::Event::Nav(n) if n.seq == initial_seq + 1 => nav = Some(n),
                dfdu_peer::Event::NavHash(h) if h.seq == initial_seq + 1 => hash_seq = Some(h.seq),
                _ => {}
            }
        }
        let nav = nav.unwrap();
        let expected = if rescan { &first } else { &second };
        assert_eq!(nav.path, expected.display().to_string());
        assert_eq!(nav.size, std::fs::metadata(expected).unwrap().len());
        runtime.tick(&mut session);
        assert_eq!(
            session.front().nav.seq,
            initial_seq + 1,
            "unchanged ticks must not resend"
        );
        session.shutdown(Duration::ZERO);
    }

    #[test]
    fn stale_hash_cannot_change_candidates() {
        let mut state = State {
            seq: 2,
            ..State::default()
        };
        state.complete((1, "old".into(), Some("hash".into())));
        assert!(state.hashes.is_empty());
    }
}

#[derive(Default, Debug)]
pub(crate) struct State {
    pub seq: u64,
    pub candidates: Vec<Candidate>,
    pub hashes: std::collections::HashMap<String, Option<String>>,
    pub expected: Option<String>,
    /// The master's file name, for telling a renamed copy from the file itself.
    pub name: Option<String>,
    pub size: Option<u64>,
    pub focus: bool,
    pub cursor: usize,
    pub footer: String,
    /// A master's latest verdict from each slave (`host/id`) for the current selection, the
    /// matches first.
    pub found: Vec<(String, dfdu_peer::NavStatus)>,
    /// A slave's queue of the master's selections; kept across them.
    pub backlog: crate::peer::backlog::Backlog,
    /// A master's count of selections waiting on each slave (`host/id`).
    pub behind: Vec<(String, usize)>,
}
#[derive(Debug)]
pub(crate) struct Candidate {
    pub path: String,
    pub size: u64,
    pub mtime: i64,
}
type Result = (u64, String, Option<String>);

/// How good a verdict is, best first, for listing slaves.
fn rank(verdict: Verdict) -> u8 {
    match verdict {
        Verdict::HashMatch => 0,
        Verdict::NameOnly => 1,
        Verdict::Pending => 2,
        Verdict::HashMismatch => 3,
        Verdict::None => 4,
    }
}

/// The host of a partner named `host/id`.
fn host(peer: &str) -> &str {
    peer.rsplit_once('/').map_or(peer, |(host, _)| host)
}

impl State {
    /// Records a slave's verdict for the current selection and updates the footer summary:
    /// the verdict itself with one slave, each slave's mark with several.
    pub fn found(&mut self, from: String, status: dfdu_peer::NavStatus) {
        match self.found.iter_mut().find(|(f, _)| *f == from) {
            Some(entry) => entry.1 = status,
            None => self.found.push((from, status)),
        }
        self.found
            .sort_by(|a, b| (rank(a.1.verdict), &a.0).cmp(&(rank(b.1.verdict), &b.0)));
        self.summarize();
    }

    /// The master's footer: the verdicts for the current selection, then any slave behind.
    fn summarize(&mut self) {
        let verdicts = match self.found.as_slice() {
            [] => mark(Verdict::Pending).to_string(),
            [(_, s)] => format!(
                "{} {} {}",
                mark(s.verdict),
                s.candidates,
                s.best.as_deref().unwrap_or("")
            ),
            all => all
                .iter()
                .map(|(from, s)| format!("{} {}", host(from), mark(s.verdict)))
                .collect::<Vec<_>>()
                .join(" · "),
        };
        let behind = (self.behind.iter())
            .map(|(from, n)| format!("{} {}", host(from), crate::peer::backlog::bar(*n)));
        self.footer = std::iter::once(verdicts)
            .chain(behind)
            .collect::<Vec<_>>()
            .join(" · ");
    }

    /// Records how many selections wait on slave `from` (`host/id`).
    pub fn behind(&mut self, from: String, queued: usize) {
        self.behind.retain(|(f, _)| *f != from);
        if queued > 0 {
            self.behind.push((from, queued));
            self.behind.sort();
        }
        self.summarize();
    }

    pub fn complete(&mut self, (seq, path, hash): Result) {
        if seq == self.seq {
            self.hashes.insert(path, hash);
        }
    }
    /// Whether `path` is a candidate that is known not to be the master's file: a different
    /// size, or the same size with a different sampled hash.
    pub fn near_miss(&self, path: &str) -> bool {
        (self.candidates.iter()).any(|c| {
            c.path == path && matches!(self.verdict(c), Verdict::NameOnly | Verdict::HashMismatch)
        })
    }

    /// Whether `c` matches the master's file in size and sampled content under another name.
    pub fn renamed(&self, c: &Candidate) -> bool {
        self.verdict(c) == Verdict::HashMatch
            && self.name.as_deref().is_some_and(|name| {
                std::path::Path::new(&c.path).file_name() != Some(std::ffi::OsStr::new(name))
            })
    }

    /// The candidate the slave reports and jumps to: a hash match, else the first.
    pub fn best(&self) -> Option<&Candidate> {
        (self.candidates.iter())
            .find(|c| self.verdict(c) == Verdict::HashMatch)
            .or_else(|| self.candidates.first())
    }

    pub fn verdict(&self, c: &Candidate) -> Verdict {
        if self.size != Some(c.size) {
            return Verdict::NameOnly;
        }
        match (self.expected.as_ref(), self.hashes.get(&c.path)) {
            (Some(a), Some(Some(b))) if a == b => Verdict::HashMatch,
            (Some(_), Some(Some(_))) => Verdict::HashMismatch,
            (_, Some(None)) => Verdict::NameOnly,
            _ => Verdict::Pending,
        }
    }
}
/// Two fixed workers share a replaceable queue. Old in-flight reads cannot publish
/// into a newer generation; moving never creates another thread.
type Queue = std::sync::Arc<(
    std::sync::Mutex<Option<Vec<(u64, String)>>>,
    std::sync::Condvar,
)>;
pub(crate) struct Workers {
    queue: Queue,
    pub results: crossbeam_channel::Receiver<Result>,
}
impl Workers {
    pub fn new() -> Self {
        let queue = std::sync::Arc::new((
            std::sync::Mutex::new(Some(Vec::<(u64, String)>::new())),
            std::sync::Condvar::new(),
        ));
        let (tx, results) = crossbeam_channel::bounded(64);
        for _ in 0..2 {
            let q = queue.clone();
            let tx = tx.clone();
            std::thread::spawn(move || {
                loop {
                    let job = {
                        let (lock, wake) = &*q;
                        let mut jobs = lock.lock().unwrap();
                        loop {
                            let Some(list) = jobs.as_mut() else {
                                return;
                            };
                            if let Some(job) = list.pop() {
                                break job;
                            }
                            jobs = wake.wait(jobs).unwrap();
                        }
                    };
                    let hash = dfdu_peer::sample_hash(std::path::Path::new(&job.1)).ok();
                    if tx.send((job.0, job.1, hash)).is_err() {
                        return;
                    }
                }
            });
        }
        Self { queue, results }
    }
    /// Adds a job behind the others.
    pub fn add(&self, job: (u64, String)) {
        if let Some(jobs) = self.queue.0.lock().unwrap().as_mut() {
            jobs.insert(0, job);
        }
        self.queue.1.notify_one();
    }
    pub fn replace(&self, jobs: Vec<(u64, String)>) {
        *self.queue.0.lock().unwrap() = Some(jobs);
        self.queue.1.notify_all();
    }
}
impl Drop for Workers {
    fn drop(&mut self) {
        *self.queue.0.lock().unwrap() = None;
        self.queue.1.notify_all();
    }
}

/// A master's slaves, when it has more than one.
fn slaves(app: &crate::app::App) -> Vec<String> {
    app.peer
        .as_ref()
        .map(|p| p.peer.status())
        .filter(|status| status.role == dfdu_peer::Role::Master && status.peers.len() > 1)
        .map(|status| status.peers)
        .unwrap_or_default()
}

pub(crate) fn panel_height(app: &crate::app::App, height: u16) -> u16 {
    let s = &app.nav;
    let slaves = slaves(app).len();
    if slaves > 1 {
        return u16::try_from(slaves)
            .unwrap_or(u16::MAX)
            .saturating_add(2)
            .min(10)
            .min(height / 2);
    }
    if (s.candidates.is_empty() && s.backlog.len() == 0)
        || app
            .peer
            .as_ref()
            .is_none_or(|p| p.peer.status().role != dfdu_peer::Role::Slave)
    {
        return 0;
    }
    u16::try_from(s.candidates.len())
        .unwrap_or(u16::MAX)
        .saturating_add(2)
        .min(8)
        .min(height / 2)
}

pub(crate) fn draw(f: &mut ratatui::Frame, app: &crate::app::App, rect: ratatui::layout::Rect) {
    if rect.height == 0 {
        return;
    }
    let s = &app.nav;
    let slaves = slaves(app);
    if !slaves.is_empty() {
        // Slaves that answered, best first, then those still searching.
        let mut lines: Vec<String> = (s.found.iter())
            .filter(|(from, _)| slaves.contains(from))
            .map(|(from, st)| {
                format!(
                    "{:<16} {} {:>3}  {}",
                    host(from),
                    mark(st.verdict),
                    st.candidates,
                    st.best.as_deref().unwrap_or("")
                )
            })
            .collect();
        lines.extend(
            (slaves.iter())
                .filter(|p| !s.found.iter().any(|(from, _)| from == *p))
                .map(|p| format!("{:<16} {}", host(p), mark(Verdict::Pending))),
        );
        f.render_widget(ratatui::widgets::Clear, rect);
        f.render_widget(
            ratatui::widgets::Paragraph::new(lines.join("\n"))
                .block(ratatui::widgets::Block::bordered().title("Found on")),
            rect,
        );
        return;
    }
    let lines: Vec<_> = s
        .candidates
        .iter()
        .enumerate()
        .skip(s.cursor.saturating_sub(4))
        .take(rect.height.saturating_sub(2) as usize)
        .map(|(i, c)| {
            format!(
                "{} {} {} {} {}",
                if i == s.cursor { ">" } else { " " },
                mark(s.verdict(c)),
                c.path,
                c.size,
                c.mtime
            )
        })
        .collect();
    // Whether the best candidate is the master's file, said where the eye already is.
    let theme = &app.theme;
    let loud_yellow = ratatui::style::Style::new()
        .fg(ratatui::style::Color::LightYellow)
        .add_modifier(ratatui::style::Modifier::BOLD);
    let sign = s.best().map(|c| match s.verdict(c) {
        Verdict::HashMatch if s.renamed(c) => ratatui::text::Span::styled(
            " ≈ SAME CONTENT, DIFFERENT NAME ",
            loud_yellow.add_modifier(ratatui::style::Modifier::REVERSED),
        ),
        Verdict::HashMatch => ratatui::text::Span::styled(" ✓ exact match ", theme.status_ok),
        Verdict::NameOnly | Verdict::HashMismatch => ratatui::text::Span::styled(
            if s.verdict(c) == Verdict::NameOnly {
                " ⚠ NOT AN EXACT MATCH: name only, size differs "
            } else {
                " ⚠ NOT AN EXACT MATCH: same size, content differs "
            },
            theme
                .status_warn
                .add_modifier(ratatui::style::Modifier::BOLD | ratatui::style::Modifier::REVERSED),
        ),
        Verdict::Pending | Verdict::None => ratatui::text::Span::raw(" … checking "),
    });
    let queue = (s.backlog.len() > 0).then(|| {
        ratatui::text::Span::raw(format!(" {} ", crate::peer::backlog::bar(s.backlog.len())))
    });
    let dropped = (s.backlog.dropped > 0).then(|| {
        ratatui::text::Span::styled(
            format!(" {} dropped ", s.backlog.dropped),
            theme.status_warn,
        )
    });
    let title = ratatui::text::Line::from_iter(
        [ratatui::text::Span::raw(if s.focus {
            "Candidates: j/k Enter Esc"
        } else {
            "Candidates: C focus"
        })]
        .into_iter()
        .chain(sign)
        .chain(queue)
        .chain(dropped),
    );
    let mut block = ratatui::widgets::Block::bordered().title(title);
    if s.best().is_some_and(|c| s.near_miss(&c.path)) {
        block = block
            .border_type(ratatui::widgets::BorderType::Thick)
            .border_style(loud_yellow);
    } else if s.best().is_some_and(|c| s.renamed(c)) {
        block = block.border_style(loud_yellow);
    }
    f.render_widget(ratatui::widgets::Clear, rect);
    f.render_widget(
        ratatui::widgets::Paragraph::new(lines.join("\n")).block(block),
        rect,
    );
}

pub(crate) struct Runtime {
    pub workers: Workers,
    index: dfdu_session::match_index::MatchIndex,
    last_selection: Option<(String, bool, u64, i64)>,
    last_nav: Option<Nav>,
    version: u64,
    followed: Option<String>,
    following: bool,
    local_moved: bool,
    generation: u64,
}
impl Runtime {
    pub fn new() -> Self {
        Self {
            workers: Workers::new(),
            index: Default::default(),
            last_selection: None,
            last_nav: None,
            version: 0,
            followed: None,
            following: false,
            local_moved: false,
            generation: 0,
        }
    }
    pub fn tick<B: dfdu_scan::Backend>(
        &mut self,
        session: &mut dfdu_session::Session<'_, B, crate::app::App>,
    ) {
        let Some(peer) = session.front().peer.as_ref().map(|p| p.peer.clone()) else {
            return;
        };
        let selected = dfdu_session::selected_path::selected(&session.front().session)
            .map(|(p, d)| (p.to_string(), d));
        match peer.status().role {
            dfdu_peer::Role::Master => {
                if crate::app::views::current(session.front()) != crate::app::views::View::Files {
                    return;
                }
                let Some((path, dir)) = selected else {
                    return;
                };
                let seq = session.front().nav.seq + 1;
                let nav = session.engine().read(|m| {
                    let ix =
                        dfdu_tree::find_path(&m.tree, &dfdu_tree::HostPath::from(path.as_str()))?;
                    let mut parents = Vec::new();
                    let mut p = m.tree.parent(ix);
                    while let Some(i) = p {
                        parents.push(node_name(&m.tree, i));
                        p = m.tree.parent(i);
                    }
                    Some(Nav {
                        seq,
                        path: path.clone(),
                        name: node_name(&m.tree, ix),
                        kind: if dir {
                            dfdu_peer::NavKind::Dir
                        } else {
                            dfdu_peer::NavKind::File
                        },
                        size: m.tree.raw_size(ix).0,
                        mtime: m.tree.mtime(ix),
                        parents,
                    })
                });
                if let Some(nav) = nav {
                    let selection = (path.clone(), dir, nav.size, nav.mtime);
                    if self.last_selection.as_ref() == Some(&selection) {
                        return;
                    }
                    self.last_selection = Some(selection);
                    session.front_mut().nav.seq = seq;
                    session.front_mut().nav.found.clear();
                    session.front_mut().nav.summarize();
                    let _ = peer.send_nav(nav);
                    // Every selection's hash, tagged with its sequence: a slave may still be
                    // working through older ones.
                    if !dir && local_files(session.front()) {
                        self.workers.add((seq, path));
                    }
                }
            }
            dfdu_peer::Role::Slave => {
                let (version, busy) = session.engine().read(|m| {
                    (
                        m.tree.version(),
                        m.status.jobs.iter().any(|j| {
                            matches!(
                                j.phase,
                                dfdu_engine::JobPhase::Running | dfdu_engine::JobPhase::Finishing
                            )
                        }),
                    )
                });
                let selected = selected.map(|s| s.0);
                if self.following {
                    if self.followed == selected {
                        self.following = false;
                    }
                } else if self.followed != selected {
                    self.local_moved = true;
                }
                if !busy
                    && !self.local_moved
                    && version != self.version
                    && let Some(nav) = self.last_nav.clone()
                {
                    self.receive(session, nav);
                }
                if !busy {
                    self.version = version;
                }
            }
            dfdu_peer::Role::Unbound => self.reset(session.front_mut()),
        }
    }
    pub fn reset(&mut self, app: &mut crate::app::App) {
        self.last_selection = None;
        self.last_nav = None;
        self.followed = None;
        self.following = false;
        self.local_moved = false;
        app.nav = State {
            seq: app.nav.seq,
            ..State::default()
        };
        self.generation += 1;
        self.workers.replace(vec![]);
    }
    /// Queues a selection from the master; [`Runtime::advance`] applies it in turn.
    pub fn queue<B: dfdu_scan::Backend>(
        &mut self,
        session: &mut dfdu_session::Session<'_, B, crate::app::App>,
        nav: Nav,
    ) {
        session.front_mut().nav.backlog.push(nav);
        self.advance(session);
        publish(session.front());
    }

    /// Applies the next queued selection once the one shown has settled and dwelled. Returns
    /// whether it applied one.
    pub fn advance<B: dfdu_scan::Backend>(
        &mut self,
        session: &mut dfdu_session::Session<'_, B, crate::app::App>,
    ) -> bool {
        let s = &session.front().nav;
        let settled = (s.candidates.iter()).all(|c| s.verdict(c) != Verdict::Pending);
        let next = (session.front_mut().nav.backlog).next(std::time::Instant::now(), settled);
        let Some((nav, hash)) = next else {
            return false;
        };
        self.receive(session, nav);
        if let Some(hash) = hash {
            session.front_mut().nav.expected = Some(hash);
            publish(session.front());
        }
        true
    }

    pub fn receive<B: dfdu_scan::Backend>(
        &mut self,
        session: &mut dfdu_session::Session<'_, B, crate::app::App>,
        nav: Nav,
    ) {
        if self.last_nav.as_ref().is_some_and(|old| nav.seq < old.seq) {
            return;
        }
        let candidates = session.engine().read(|m| {
            let parents: Vec<_> = nav.parents.iter().map(|s| s.as_bytes()).collect();
            self.index
                .ranked_candidates(
                    &m.tree,
                    nav.size,
                    nav.name.as_bytes(),
                    &parents,
                    nav.mtime,
                    nav.kind == dfdu_peer::NavKind::Dir,
                )
                .into_iter()
                .map(|ix| Candidate {
                    path: m.tree.host_path(ix).to_string(),
                    size: m.tree.raw_size(ix).0,
                    mtime: m.tree.mtime(ix),
                })
                .collect::<Vec<_>>()
        });
        let expected = if session.front().nav.seq == nav.seq {
            session.front().nav.expected.clone()
        } else {
            None
        };
        self.generation += 1;
        let local = local_files(session.front());
        let jobs = candidates
            .iter()
            .filter(|c| local && c.size == nav.size && nav.kind == dfdu_peer::NavKind::File)
            .rev()
            .map(|c| (self.generation, c.path.clone()))
            .collect();
        let best = candidates.first().map(|c| c.path.clone());
        let backlog = std::mem::take(&mut session.front_mut().nav.backlog);
        session.front_mut().nav = State {
            seq: nav.seq,
            candidates,
            backlog,
            expected,
            name: Some(nav.name.clone()),
            size: (local && nav.kind == dfdu_peer::NavKind::File).then_some(nav.size),
            ..State::default()
        };
        self.last_nav = Some(nav);
        self.local_moved = false;
        self.workers.replace(jobs);
        self.following = best.is_some();
        if let Some(path) = &best {
            jump(session, path);
        }
        self.followed = best.or_else(|| {
            dfdu_session::selected_path::selected(&session.front().session)
                .map(|(p, _)| p.to_string())
        });
        publish(session.front());
    }
    pub fn complete(&self, app: &mut crate::app::App, result: Result) {
        let Some(peer) = app.peer.as_ref().map(|p| p.peer.clone()) else {
            return;
        };
        if peer.status().role == dfdu_peer::Role::Master {
            if let Some(hash) = result.2 {
                let _ = peer.send_nav_hash(dfdu_peer::NavHash {
                    seq: result.0,
                    hash,
                });
            }
        } else if result.0 == self.generation {
            app.nav.complete((app.nav.seq, result.1, result.2));
            publish(app);
        }
    }
}
pub(crate) fn publish(app: &crate::app::App) {
    let Some(p) = &app.peer else {
        return;
    };
    let s = &app.nav;
    let best = s.best();
    let _ = p.peer.send_nav_status(dfdu_peer::NavStatus {
        seq: s.seq,
        best: best.map(|c| c.path.clone()),
        candidates: s.candidates.len(),
        verdict: best.map_or(Verdict::None, |c| s.verdict(c)),
        queued: s.backlog.len(),
    });
}
pub(crate) fn jump<B: dfdu_scan::Backend>(
    session: &mut dfdu_session::Session<'_, B, crate::app::App>,
    path: &str,
) {
    let file = session.engine().read(|m| {
        let path = dfdu_tree::HostPath::from(path);
        let ix = dfdu_tree::find_path(&m.tree, &path)?;
        if m.tree.kind(ix) == dfdu_tree::Kind::Dir {
            return None;
        }
        let mut root = ix;
        while let Some(parent) = m.tree.parent(root) {
            root = parent;
        }
        Some((path, m.tree.host_path(root)))
    });
    let fx = if let Some((path, root)) = file {
        crate::app::views::carry(
            session.front_mut(),
            dfdu_session::view::Then::show(path, root),
        )
    } else {
        let gone = session.go_to_path(path);
        crate::overlay::goto::gone_to(session.front_mut(), gone)
    };
    let _ = session.carry_out(fx);
}

fn local_files(app: &crate::app::App) -> bool {
    app.session.outside.local && app.session.from_file.is_none()
}
fn node_name(tree: &dfdu_tree::Tree, ix: dfdu_tree::Ix) -> String {
    if tree.parent(ix).is_none() {
        let path = tree.host_path(ix);
        String::from_utf8_lossy(path.file_name().unwrap_or(tree.name(ix))).into_owned()
    } else {
        String::from_utf8_lossy(tree.name(ix)).into_owned()
    }
}
