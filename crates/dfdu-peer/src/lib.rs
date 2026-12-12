//! Local instance registration and authenticated SSH/stdin peer transport.
#![cfg(unix)]
mod discovery;
#[cfg(test)]
mod sample_tests;
#[cfg(test)]
mod tests;
pub use discovery::{Beacon, DISCOVERY_PORT, discover, discover_for, remote_peers};

use crossbeam_channel::{Receiver, Sender, unbounded};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    net::Shutdown,
    os::fd::AsFd,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const DEFAULT_REMOTE_BIN: &str = "~/.local/bin/dfdu";
const LIMIT: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
/// Allowed before the hello exchange; ssh may spend this long on auth fallbacks.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
// SSH can close stdout just before writing its final diagnostic to stderr.
const SSH_ERROR_GRACE: Duration = Duration::from_millis(100);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    #[default]
    Unbound,
    Master,
    Slave,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub role: Role,
    /// The bound partners as `host/id`: a slave's one master, or a master's slaves.
    pub peers: Vec<String>,
}
#[derive(Clone, Debug)]
pub enum Event {
    Nav(Nav),
    NavHash(NavHash),
    /// A slave's verdict, with the slave it came from (`host/id`).
    NavStatus {
        from: String,
        status: NavStatus,
    },
    Status(Status),
    Error(String),
}
/// Navigation metadata. Paths are opaque strings, never local paths on the receiver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nav {
    pub seq: u64,
    pub path: String,
    pub name: String,
    pub kind: NavKind,
    pub size: u64,
    /// Signed Unix seconds, including times before 1970.
    pub mtime: i64,
    /// Parent names, nearest first.
    pub parents: Vec<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NavKind {
    File,
    Dir,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NavHash {
    pub seq: u64,
    /// Lowercase hexadecimal sampled XXH3-128 digest from [`sample_hash`].
    pub hash: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    HashMatch,
    HashMismatch,
    Pending,
    NameOnly,
    None,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NavStatus {
    pub seq: u64,
    pub best: Option<String>,
    pub candidates: usize,
    pub verdict: Verdict,
    /// Selections waiting behind this one on the slave. Older slaves leave it out.
    #[serde(default)]
    pub queued: usize,
}

/// Hash the whole file up to 100 KiB, otherwise its first and last 50 KiB.
/// The sampled bytes are followed by the file length as a little-endian u64.
/// Returns a zero-padded, lowercase hexadecimal XXH3-128 digest.
pub fn sample_hash(path: &Path) -> io::Result<String> {
    const EDGE: usize = 50 * 1024;
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    let sample_len = len.min(2 * EDGE as u64) as usize;
    let mut bytes = vec![0; sample_len];
    if len <= 2 * EDGE as u64 {
        file.read_exact(&mut bytes)?;
    } else {
        file.read_exact(&mut bytes[..EDGE])?;
        file.seek(SeekFrom::Start(len - EDGE as u64))?;
        file.read_exact(&mut bytes[EDGE..])?;
    }
    bytes.extend_from_slice(&len.to_le_bytes());
    Ok(format!("{:032x}", twox_hash::XxHash3_128::oneshot(&bytes)))
}
/// The most selections (and as many hashes) a mailbox holds; past it the oldest go.
pub const QUEUE: usize = 200;
/// Frames are added to a link's output only while it holds less than this.
const CHUNK: usize = 8 * 1024;
#[derive(Default)]
struct Pending {
    navs: std::collections::VecDeque<Nav>,
    hashes: std::collections::VecDeque<NavHash>,
    status: Option<NavStatus>,
}
impl Pending {
    /// Queues `nav` behind the others; older or repeated sequences are ignored.
    fn nav(&mut self, nav: Nav) {
        if self.navs.back().is_none_or(|old| nav.seq > old.seq) {
            self.navs.push_back(nav);
            if self.navs.len() > QUEUE {
                self.navs.pop_front();
            }
        }
    }
    fn hash(&mut self, hash: NavHash) {
        self.hashes.push_back(hash);
        if self.hashes.len() > QUEUE {
            self.hashes.pop_front();
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Instance {
    pub id: String,
    pub host: String,
    pub pid: u32,
    pub roots: Vec<PathBuf>,
    /// Unix seconds at registration.
    pub started: u64,
    pub role: Role,
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
enum Frame {
    Nav(Nav),
    #[serde(rename = "nav_hash")]
    NavHash(NavHash),
    #[serde(rename = "nav_status")]
    NavStatus(NavStatus),
    Hello(Hello),
    Swap {},
    #[serde(rename = "swap_ok")]
    SwapOk {},
    Ping {},
    Bye {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}
#[derive(Serialize, Deserialize, Debug)]
struct Hello {
    proto: u32,
    id: String,
    host: String,
    role: Role,
}
enum Control {
    Bind(String, String),
    Unbind,
    /// Unbind the slave with this instance id only.
    UnbindPeer(String),
    Swap,
    Stop(Option<Sender<()>>),
}

pub struct Peer {
    instance: Instance,
    status: Arc<Mutex<Status>>,
    events: Receiver<Event>,
    pending: Arc<Mutex<Pending>>,
    control: Sender<Control>,
    worker: Option<thread::JoinHandle<()>>,
    dir: PathBuf,
}
fn random_id() -> io::Result<String> {
    let mut bytes = [0u8; 4];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
fn stale_error(e: &io::Error) -> bool {
    // Darwin also reports ECONNREFUSED for a full live listener backlog.
    e.raw_os_error() == Some(libc::ENOENT)
        || (cfg!(target_os = "linux") && e.raw_os_error() == Some(libc::ECONNREFUSED))
}
fn nonblocking(fd: &impl AsFd) -> io::Result<()> {
    let flags = rustix::fs::fcntl_getfl(fd)?;
    rustix::fs::fcntl_setfl(fd, flags | rustix::fs::OFlags::NONBLOCK)?;
    Ok(())
}
fn connect_local(path: &Path) -> io::Result<UnixStream> {
    use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
    let address = SocketAddrUnix::new(path)?;
    #[cfg(not(target_vendor = "apple"))]
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    #[cfg(target_vendor = "apple")]
    let flags = SocketFlags::empty();
    let fd = rustix::net::socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None)?;
    // Darwin has no atomic SOCK_CLOEXEC/SOCK_NONBLOCK socket flags.
    rustix::io::fcntl_setfd(&fd, rustix::io::FdFlags::CLOEXEC)?;
    let stream = UnixStream::from(fd);
    nonblocking(&stream)?;
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    loop {
        let e = match rustix::net::connect(&stream, &address) {
            Ok(()) => return Ok(stream),
            Err(e) => io::Error::from(e),
        };
        match e.raw_os_error() {
            Some(libc::EISCONN) => return Ok(stream),
            Some(libc::EINPROGRESS | libc::EALREADY) => {
                use rustix::event::{PollFd, PollFlags, Timespec, poll};
                let mut fds = [PollFd::new(&stream, PollFlags::OUT)];
                let timeout = Timespec {
                    tv_sec: 0,
                    tv_nsec: 5_000_000,
                };
                match poll(&mut fds, Some(&timeout)) {
                    Ok(n) if n > 0 => {
                        if let Some(e) = stream.take_error()? {
                            return Err(e);
                        }
                        return Ok(stream);
                    }
                    Ok(_) | Err(rustix::io::Errno::INTR) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Some(libc::EAGAIN | libc::EINTR) => thread::sleep(Duration::from_millis(5)),
            _ => return Err(e),
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "peer connect timed out",
            ));
        }
    }
}
struct Transport {
    child: Child,
    host: String,
    stderr: Vec<u8>,
    stop: Arc<AtomicBool>,
    threads: Vec<thread::JoinHandle<()>>,
}
impl Transport {
    fn drain_stderr(&mut self) {
        const STDERR_LIMIT: usize = 8192;
        let Some(stderr) = &mut self.child.stderr else {
            return;
        };
        let mut bytes = [0; 4096];
        // Drain even after the buffer fills so SSH cannot block on its stderr pipe.
        // Bound each tick and keep the tail, where SSH normally writes the failure.
        for _ in 0..32 {
            match stderr.read(&mut bytes) {
                Ok(0) => break,
                Ok(n) => {
                    self.stderr.extend_from_slice(&bytes[..n]);
                    let excess = self.stderr.len().saturating_sub(STDERR_LIMIT);
                    self.stderr.drain(..excess);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }

    fn diagnostic(&mut self, cause: &io::Error) -> String {
        self.drain_stderr();
        // Put the final diagnostic before banner noise in a narrow status line.
        let stderr = String::from_utf8_lossy(&self.stderr)
            .lines()
            .rev()
            .map(|line| {
                line.chars()
                    .filter(|c| !c.is_control() || c.is_whitespace())
                    .collect::<String>()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if stderr.is_empty() || cause.kind() == io::ErrorKind::ConnectionAborted {
            // An explicit peer refusal is more useful than an SSH login banner.
            format!("ssh to {}: {cause}", self.host)
        } else {
            format!("ssh to {}: {stderr} ({cause})", self.host)
        }
    }
}
impl Drop for Transport {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(pid) = rustix::process::Pid::from_raw(self.child.id() as i32) {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
fn pump(mut input: impl Read, mut output: impl Write, stop: Arc<AtomicBool>) {
    let mut bytes = [0; 8192];
    while !stop.load(Ordering::Relaxed) {
        match input.read(&mut bytes) {
            Ok(0) => break,
            Ok(n) => {
                let mut pending = &bytes[..n];
                while !pending.is_empty() && !stop.load(Ordering::Relaxed) {
                    match output.write(pending) {
                        Ok(0) => return,
                        Ok(n) => pending = &pending[n..],
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5))
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => return,
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}
fn error(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}
fn directory() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME").ok_or_else(|| error("HOME is not set"))?;
    Ok(PathBuf::from(home).join(".local/state/dfdu/peers"))
}
fn socket(dir: &Path, id: &str) -> io::Result<PathBuf> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(error("invalid peer ID"));
    }
    let path = dir.join(format!("{id}.sock"));
    if path.as_os_str().as_bytes().len() >= 104 {
        return Err(error("peer socket path exceeds 103 bytes"));
    }
    Ok(path)
}
fn metadata(dir: &Path, instance: &Instance) -> io::Result<()> {
    let temporary = dir.join(format!("{}.tmp", instance.id));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        serde_json::to_writer(&mut file, instance).map_err(io::Error::other)?;
        fs::rename(&temporary, dir.join(format!("{}.json", instance.id)))
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
impl Peer {
    pub fn start(roots: Vec<PathBuf>) -> io::Result<Self> {
        Self::start_in(directory()?, roots)
    }
    fn start_in(dir: PathBuf, roots: Vec<PathBuf>) -> io::Result<Self> {
        DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
        let info = fs::symlink_metadata(&dir)?;
        if !info.is_dir() || info.uid() != rustix::process::geteuid().as_raw() {
            return Err(error("peer directory must be owned by the current user"));
        }
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let instance = Instance {
            id: random_id()?,
            host: rustix::system::uname()
                .nodename()
                .to_string_lossy()
                .into_owned(),
            pid: std::process::id(),
            roots,
            started: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            role: Role::Unbound,
        };
        let path = socket(&dir, &instance.id)?;
        let listener = UnixListener::bind(&path)?;
        if let Err(e) = (|| {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            listener.set_nonblocking(true)?;
            metadata(&dir, &instance)
        })() {
            let _ = fs::remove_file(path);
            return Err(e);
        }
        let (control, rx) = unbounded();
        let (tx, events) = unbounded();
        let status = Arc::new(Mutex::new(Status::default()));
        let shared = status.clone();
        let registration = instance.clone();
        let worker_dir = dir.clone();
        let pending = Arc::new(Mutex::new(Pending::default()));
        let outgoing = pending.clone();
        let worker = thread::spawn(move || {
            run(listener, rx, tx, shared, registration, worker_dir, outgoing)
        });
        Ok(Self {
            instance,
            status,
            events,
            pending,
            control,
            worker: Some(worker),
            dir,
        })
    }
    pub fn id(&self) -> &str {
        &self.instance.id
    }
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }
    /// Queue a bind. Connection failures are reported through `events`.
    pub fn bind(&self, target: &str, remote_bin: &str) -> io::Result<()> {
        parse_target(target)?;
        self.control
            .send(Control::Bind(target.into(), remote_bin.into()))
            .map_err(|_| error("peer stopped"))
    }
    /// Ask the bound slave to become master. Only a master with exactly one slave can.
    pub fn swap(&self) -> io::Result<()> {
        self.check_role(Role::Master)?;
        if self.status().peers.len() != 1 {
            return Err(error("swap needs exactly one slave"));
        }
        self.control.send(Control::Swap).map_err(io::Error::other)
    }

    /// Queue a selection for every slave, in order, up to [`QUEUE`] unsent. Sequence numbers must
    /// increase within a binding. Only a bound master may send. Older or duplicate sequences are
    /// ignored; receivers also check sequences.
    pub fn send_nav(&self, nav: Nav) -> io::Result<()> {
        self.check_role(Role::Master)?;
        check_size(&Frame::Nav(nav.clone()))?;
        self.pending.lock().unwrap().nav(nav);
        Ok(())
    }
    /// Send the bound master's sampled hash for a selection it sent. Hashes for selections not
    /// sent are discarded by the transport.
    pub fn send_nav_hash(&self, hash: NavHash) -> io::Result<()> {
        self.check_role(Role::Master)?;
        check_size(&Frame::NavHash(hash.clone()))?;
        self.pending.lock().unwrap().hash(hash);
        Ok(())
    }
    /// Send the bound slave's verdict for a received selection, the one it is showing.
    /// Status for a selection not received is discarded. Unsent verdicts coalesce.
    pub fn send_nav_status(&self, status: NavStatus) -> io::Result<()> {
        self.check_role(Role::Slave)?;
        let mut pending = self.pending.lock().unwrap();
        if pending
            .status
            .as_ref()
            .is_none_or(|old| status.seq >= old.seq)
        {
            pending.status = Some(status);
        }
        Ok(())
    }
    fn check_role(&self, role: Role) -> io::Result<()> {
        if self.status().role == role {
            Ok(())
        } else {
            Err(error(
                "navigation requires a bound peer with the correct role",
            ))
        }
    }
    /// Unbind every partner.
    pub fn unbind(&self) {
        let _ = self.control.send(Control::Unbind);
    }
    /// Unbind one slave of a master, by instance id; the others stay bound.
    pub fn unbind_peer(&self, id: &str) {
        let _ = self.control.send(Control::UnbindPeer(id.into()));
    }
    /// Return a hook for the application's signal worker or panic hook.
    /// Calling it requests shutdown and registration cleanup without installing global handlers.
    /// Do not call from a raw signal handler; use a signal iterator or the application's event loop.
    pub fn cleanup_hook(&self) -> impl Fn() + Send + Sync + 'static {
        let control = self.control.clone();
        let dir = self.dir.clone();
        let id = self.instance.id.clone();
        move || {
            let (done, stopped) = crossbeam_channel::bounded(1);
            if control.send(Control::Stop(Some(done))).is_ok() && !thread::panicking() {
                // Signal workers wait for transport teardown. A panic hook cannot wait:
                // it may run on the worker itself or a bridge the worker must join.
                let _ = stopped.recv();
            }
            if let Ok(path) = socket(&dir, &id) {
                let _ = fs::remove_file(path);
            }
            let _ = fs::remove_file(dir.join(format!("{id}.json")));
        }
    }
}
use std::os::unix::fs::MetadataExt;
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.control.send(Control::Stop(None));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if let Ok(path) = socket(&self.dir, self.id()) {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_file(self.dir.join(format!("{}.json", self.id())));
    }
}

/// List registrations, removing entries with a dead process or definitively stale endpoint.
/// On Darwin, a live process's refused connection is retained because a full backlog also refuses.
pub fn list() -> io::Result<Vec<Instance>> {
    list_in(&directory()?)
}
fn list_in(dir: &Path) -> io::Result<Vec<Instance>> {
    let entries = match fs::read_dir(dir) {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let mut result = vec![];
    for entry in entries {
        let entry = entry?;
        if entry.path().extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let Ok(bytes) = fs::read(entry.path()) else {
            continue;
        };
        let Ok(instance) = serde_json::from_slice::<Instance>(&bytes) else {
            continue;
        };
        if entry.file_name() != format!("{}.json", instance.id).as_str() {
            continue;
        }
        let Ok(path) = socket(dir, &instance.id) else {
            continue;
        };
        let dead = instance.pid > i32::MAX as u32
            || rustix::process::Pid::from_raw(instance.pid as i32).is_none_or(|pid| {
                rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH)
            });
        if dead || connect_local(&path).is_err_and(|e| stale_error(&e)) {
            let _ = fs::remove_file(path);
            let _ = fs::remove_file(entry.path());
        } else {
            result.push(instance);
        }
    }
    result.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(result)
}

fn parse_target(target: &str) -> io::Result<(Option<String>, String)> {
    let parts: Vec<_> = target.split_whitespace().collect();
    let (host, id) = match parts.as_slice() {
        [host, id] => (Some((*host).to_string()), (*id).to_string()),
        [one] => match one.rsplit_once(':') {
            Some((host, id)) => (Some(host.to_string()), id.to_string()),
            None => (None, (*one).to_string()),
        },
        _ => return Err(error("use ID, HOST ID, or HOST:ID")),
    };
    if let Some(host) = &host
        && (host.is_empty()
            || host.starts_with('-')
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-@".contains(&b)))
    {
        return Err(error("invalid SSH host"));
    }
    socket(Path::new(""), &id)?;
    Ok((host, id))
}
fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
fn connect(dir: &Path, target: &str, bin: &str) -> io::Result<(UnixStream, Option<Transport>)> {
    let (host, id) = parse_target(target)?;
    let Some(host) = host else {
        return Ok((connect_local(&socket(dir, &id)?)?, None));
    };
    let binary = if let Some(rest) = bin.strip_prefix("~/") {
        format!("\"$HOME\"/{}", quote(rest))
    } else {
        quote(bin)
    };
    let child = Command::new(std::env::var_os("DFDU_SSH").unwrap_or_else(|| "ssh".into()))
        .args([
            "-T",
            "-o",
            "BatchMode=yes",
            &host,
            &format!("{binary} peer-attach {}", quote(&id)),
        ])
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut transport = Transport {
        child,
        host,
        stderr: vec![],
        stop: Arc::new(AtomicBool::new(false)),
        threads: vec![],
    };
    let (stream, bridge) = UnixStream::pair()?;
    let to_child = bridge.try_clone()?;
    let input = transport.child.stdin.take().unwrap();
    let output = transport.child.stdout.take().unwrap();
    nonblocking(&to_child)?;
    nonblocking(&bridge)?;
    nonblocking(&input)?;
    nonblocking(&output)?;
    nonblocking(transport.child.stderr.as_ref().unwrap())?;
    let stop = transport.stop.clone();
    transport
        .threads
        .push(thread::spawn(move || pump(to_child, input, stop)));
    let stop = transport.stop.clone();
    transport.threads.push(thread::spawn(move || {
        pump(output, &bridge, stop);
        let _ = bridge.shutdown(Shutdown::Both);
    }));
    Ok((stream, Some(transport)))
}

fn check_size(frame: &Frame) -> io::Result<()> {
    if serde_json::to_vec(frame).map_err(io::Error::other)?.len() + 1 > LIMIT {
        Err(error("peer frame exceeds 64 KiB"))
    } else {
        Ok(())
    }
}
struct Link {
    stream: UnixStream,
    transport: Option<Transport>,
    failure: Option<(Instant, io::Error)>,
    input: Vec<u8>,
    output: Vec<u8>,
    last: Instant,
    ping: Instant,
    role: Role,
    ready: bool,
    /// The partner, `host/id`, once the hello exchange is done.
    peer: Option<String>,
    swapping: bool,
    sent_seq: Option<u64>,
    received_seq: Option<u64>,
    incoming: Pending,
    outgoing: Pending,
}
impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}
impl Link {
    fn new(
        stream: UnixStream,
        child: Option<Transport>,
        role: Role,
        id: &str,
        host: &str,
    ) -> io::Result<Self> {
        let mut link = Self {
            stream,
            transport: child,
            failure: None,
            input: vec![],
            output: vec![],
            last: Instant::now(),
            ping: Instant::now(),
            role,
            ready: false,
            peer: None,
            swapping: false,
            sent_seq: None,
            received_seq: None,
            incoming: Pending::default(),
            outgoing: Pending::default(),
        };
        link.stream.set_nonblocking(true)?;
        link.queue(Frame::Hello(Hello {
            proto: 1,
            id: id.into(),
            host: host.into(),
            role,
        }));
        Ok(link)
    }
    fn start_swap(&mut self) {
        if self.ready && self.role == Role::Master && !self.swapping {
            self.swapping = true;
            self.outgoing = Pending::default();
            self.queue(Frame::Swap {});
        }
    }
    fn flip(&mut self, role: Role) {
        self.role = role;
        self.swapping = false;
        self.sent_seq = None;
        self.received_seq = None;
        self.incoming = Pending::default();
        self.outgoing = Pending::default();
    }
    fn queue(&mut self, frame: Frame) {
        self.output.extend(serde_json::to_vec(&frame).unwrap());
        self.output.push(b'\n');
    }
    fn flush(&mut self) -> io::Result<()> {
        while !self.output.is_empty() {
            match self.stream.write(&self.output) {
                Ok(0) => return Err(error("peer closed")),
                Ok(n) => {
                    self.output.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    fn poll(&mut self) -> io::Result<Option<String>> {
        if let Some(transport) = &mut self.transport {
            transport.drain_stderr();
        }
        if let Some((at, _)) = &self.failure {
            return if at.elapsed() < SSH_ERROR_GRACE {
                Ok(None)
            } else {
                Err(self.failure.take().unwrap().1)
            };
        }
        match self.poll_stream() {
            Err(e) if self.transport.is_some() => {
                self.failure = Some((Instant::now(), e));
                Ok(None)
            }
            result => result,
        }
    }
    fn poll_stream(&mut self) -> io::Result<Option<String>> {
        if self.output.len() > LIMIT {
            return Err(error("peer is not reading: pending output exceeds 64 KiB"));
        }
        self.flush()?;
        let mut peer = None;
        let mut bytes = [0; 4096];
        // Bound work per tick so an abusive writer cannot starve control messages.
        for _ in 0..32 {
            match self.stream.read(&mut bytes) {
                Ok(0) => return Err(error("peer closed")),
                Ok(n) => {
                    for byte in &bytes[..n] {
                        if self.input.len() >= LIMIT {
                            return Err(error("peer frame exceeds 64 KiB"));
                        }
                        self.input.push(*byte);
                        if *byte != b'\n' {
                            continue;
                        }
                        let frame: Frame =
                            serde_json::from_slice(&self.input).map_err(io::Error::other)?;
                        self.input.clear();
                        match frame {
                            Frame::Hello(Hello {
                                proto: 1,
                                id,
                                host,
                                role,
                            }) if !self.ready
                                && role != self.role
                                && role != Role::Unbound
                                && !id.is_empty()
                                && !host.is_empty() =>
                            {
                                self.ready = true;
                                peer = Some(format!("{host}/{id}"));
                            }
                            Frame::Nav(nav) if self.ready && self.role == Role::Slave => {
                                if self.received_seq.is_none_or(|seq| nav.seq > seq) {
                                    self.received_seq = Some(nav.seq);
                                    self.incoming.nav(nav);
                                }
                            }
                            Frame::NavHash(hash) if self.ready && self.role == Role::Slave => {
                                if self.received_seq.is_some_and(|seq| hash.seq <= seq) {
                                    self.incoming.hash(hash);
                                }
                            }
                            Frame::NavStatus(status) if self.ready && self.role == Role::Master => {
                                // A slave works through its queue: older verdicts count.
                                if self.sent_seq.is_some_and(|seq| status.seq <= seq) {
                                    self.incoming.status = Some(status);
                                }
                            }
                            Frame::Swap {} if self.ready => {
                                if self.role == Role::Slave && !self.swapping {
                                    self.queue(Frame::SwapOk {});
                                    self.flip(Role::Master);
                                }
                            }
                            Frame::SwapOk {} if self.ready => {
                                if self.role == Role::Master && self.swapping {
                                    self.flip(Role::Slave);
                                }
                            }
                            Frame::Ping {} if self.ready => {}
                            Frame::Bye { reason } => {
                                return Err(io::Error::new(
                                    io::ErrorKind::ConnectionAborted,
                                    reason.unwrap_or_else(|| "peer disconnected".into()),
                                ));
                            }
                            _ => return Err(error("invalid peer handshake or protocol")),
                        }
                        self.last = Instant::now();
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        let limit = if self.ready {
            TIMEOUT
        } else {
            HANDSHAKE_TIMEOUT
        };
        if self.last.elapsed() >= limit {
            return Err(error("peer timed out"));
        }
        if self.ready && self.ping.elapsed() >= Duration::from_secs(2) {
            self.queue(Frame::Ping {});
            self.ping = Instant::now();
        }
        Ok(peer)
    }
}
fn publish(
    status: &Arc<Mutex<Status>>,
    tx: &Sender<Event>,
    instance: &mut Instance,
    dir: &Path,
    value: Status,
) {
    instance.role = value.role;
    let _ = metadata(dir, instance);
    *status.lock().unwrap() = value.clone();
    let _ = tx.send(Event::Status(value));
}
struct Registration {
    dir: PathBuf,
    id: String,
}
impl Drop for Registration {
    fn drop(&mut self) {
        if let Ok(path) = socket(&self.dir, &self.id) {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_file(self.dir.join(format!("{}.json", self.id)));
    }
}
fn run(
    listener: UnixListener,
    rx: Receiver<Control>,
    tx: Sender<Event>,
    status: Arc<Mutex<Status>>,
    mut instance: Instance,
    dir: PathBuf,
    pending: Arc<Mutex<Pending>>,
) {
    let _responder = discovery::responder(dir.clone(), instance.id.clone());
    let registration = Registration {
        dir: dir.clone(),
        id: instance.id.clone(),
    };
    let mut links: Vec<Link> = Vec::new();
    let mut shown = Status::default();
    loop {
        while let Ok(control) = rx.try_recv() {
            match control {
                Control::Stop(done) => {
                    for link in &mut links {
                        link.queue(Frame::Bye { reason: None });
                        let _ = link.flush();
                    }
                    drop(links);
                    drop(registration);
                    if let Some(done) = done {
                        let _ = done.send(());
                    }
                    return;
                }
                Control::Swap => {
                    if let [link] = links.as_mut_slice() {
                        link.start_swap();
                    }
                }
                Control::Unbind => {
                    for link in &mut links {
                        link.queue(Frame::Bye { reason: None });
                        let _ = link.flush();
                    }
                    links.clear();
                }
                Control::UnbindPeer(id) => {
                    let suffix = format!("/{id}");
                    links.retain_mut(|link| {
                        let it = link.peer.as_ref().is_some_and(|p| p.ends_with(&suffix));
                        if it {
                            link.queue(Frame::Bye { reason: None });
                            let _ = link.flush();
                        }
                        !it
                    });
                }
                Control::Bind(target, bin) => {
                    if links.iter().any(|link| link.role == Role::Slave) {
                        let _ = tx.send(Event::Error("a slave binds no peers of its own".into()));
                        continue;
                    }
                    match connect(&dir, &target, &bin).and_then(|(s, c)| {
                        Link::new(s, c, Role::Master, &instance.id, &instance.host)
                    }) {
                        Ok(value) => links.push(value),
                        Err(e) => {
                            let target = target.split_whitespace().collect::<Vec<_>>().join(" ");
                            let _ = tx.send(Event::Error(format!("cannot bind: {e} ({target})")));
                        }
                    }
                }
            }
        }
        for _ in 0..16 {
            match listener.accept() {
                Ok((stream, _)) if links.is_empty() => {
                    // Listing probes connect and immediately close without a handshake.
                    let mut byte = [0u8; 1];
                    if matches!(
                        rustix::net::recv(
                            &stream,
                            &mut byte,
                            rustix::net::RecvFlags::PEEK | rustix::net::RecvFlags::DONTWAIT
                        ),
                        Ok((0, _))
                    ) {
                        continue;
                    }
                    match Link::new(stream, None, Role::Slave, &instance.id, &instance.host) {
                        Ok(value) => links.push(value),
                        Err(e) => {
                            let _ = tx.send(Event::Error(e.to_string()));
                        }
                    }
                }
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(true);
                    let _ = stream.write_all(
                        b"{\"bye\":{\"reason\":\"peer is already bound or connecting\"}}\n",
                    );
                }
                Err(_) => break,
            }
        }
        let queued = std::mem::take(&mut *pending.lock().unwrap());
        let mut flipped = false;
        // Held until any change of role is published: a swap's first selection can arrive in
        // the same read as the swap, and must not reach the browser as its old role.
        let mut received = Vec::new();
        links.retain_mut(|active| {
            if active.ready && !active.swapping {
                if active.role == Role::Master {
                    for nav in &queued.navs {
                        if active.sent_seq.is_none_or(|seq| nav.seq > seq) {
                            active.sent_seq = Some(nav.seq);
                            active.outgoing.nav(nav.clone());
                        }
                    }
                    for hash in &queued.hashes {
                        if active.sent_seq.is_some_and(|seq| hash.seq <= seq) {
                            active.outgoing.hash(hash.clone());
                        }
                    }
                } else if let Some(status) = &queued.status
                    && active.received_seq.is_some_and(|seq| status.seq <= seq)
                {
                    active.outgoing.status = Some(status.clone());
                }
                // Feed the stream as it drains, so a blocked peer holds at most the queue: each
                // hash after its selection.
                while active.output.len() < CHUNK {
                    let out = &mut active.outgoing;
                    let hash_due = (out.hashes.front())
                        .is_some_and(|h| out.navs.front().is_none_or(|n| h.seq < n.seq));
                    let frame = if hash_due {
                        out.hashes.pop_front().map(Frame::NavHash)
                    } else if let Some(nav) = out.navs.pop_front() {
                        Some(Frame::Nav(nav))
                    } else {
                        out.status.take().map(Frame::NavStatus)
                    };
                    let Some(frame) = frame else { break };
                    active.queue(frame);
                }
            }
            let previous_role = active.role;
            let result = active.poll();
            flipped |= previous_role != active.role;
            received.extend(active.incoming.navs.drain(..).map(Event::Nav));
            received.extend(active.incoming.hashes.drain(..).map(Event::NavHash));
            if let Some(status) = active.incoming.status.take() {
                let from = active.peer.clone().unwrap_or_default();
                received.push(Event::NavStatus { from, status });
            }
            match result {
                Ok(Some(id)) => {
                    active.peer = Some(id);
                    true
                }
                Ok(None) => true,
                Err(e) => {
                    let message = active
                        .transport
                        .as_mut()
                        .map_or_else(|| e.to_string(), |transport| transport.diagnostic(&e));
                    let message = match &active.peer {
                        Some(peer) => format!("{peer}: {message}"),
                        None => message,
                    };
                    let _ = tx.send(Event::Error(message));
                    false
                }
            }
        });
        if flipped {
            *pending.lock().unwrap() = Pending::default();
        }
        let ready: Vec<&Link> = links.iter().filter(|link| link.peer.is_some()).collect();
        let now = Status {
            role: ready.first().map_or(Role::Unbound, |link| link.role),
            peers: ready.iter().filter_map(|link| link.peer.clone()).collect(),
        };
        if now != shown {
            shown = now.clone();
            publish(&status, &tx, &mut instance, &dir, now);
        }
        for event in received {
            let _ = tx.send(event);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Bridge standard input and output to a registered instance until either side closes.
/// The stdin reader is detached if the socket closes first; the command should exit afterwards.
pub fn attach(id: &str) -> io::Result<()> {
    let mut stream = connect_local(&socket(&directory()?, id)?)?;
    stream.set_nonblocking(false)?;
    let mut input = stream.try_clone()?;
    thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut input);
        let _ = input.shutdown(Shutdown::Both);
    });
    // StdoutLock enables Linux io::copy's splice path, which can hold the stdout
    // pipe lock while waiting for socket input. That blocks even sshd's
    // nonblocking pipe reader, preventing it from forwarding stdin to us.
    let result = io::copy(&mut stream, &mut io::stdout());
    let _ = stream.shutdown(Shutdown::Both);
    result.map(|_| ())
}
