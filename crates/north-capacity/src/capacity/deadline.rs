use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::Value;
use tokio::process::Command;
use tokio::signal::unix::{Signal as Incoming, SignalKind, signal};
use north_foundation::foundation::exit::{KILLED, NO_VERDICT, TIMED_OUT};
use super::lease_lifecycle::{Ledger, Phase};
use north_base::platform::attribution::{self, Cause, Harness};

const USAGE: &str = "usage: north capacity deadline [--wall] LEASE_FILE|held|- SECONDS -- COMMAND...";
/// The lease the caller itself runs under, or none.
const HELD: &str = "held";
const POLL: Duration = Duration::from_millis(250);
const KILL_AFTER: Duration = Duration::from_secs(5);
const REPORT_PATIENCE: Duration = Duration::from_secs(2);
const ANCESTRY_LIMIT: usize = 256;
const DRIVEN_CLOCK: &str = "NORTH_CAPACITY_DEADLINE_CLOCK";
const SLOT_WAITS: &str = "slot-waits";

pub fn run(arguments: &[String]) -> u8 {
    let (wall, arguments) = match arguments.split_first() {
        Some((flag, rest)) if flag == "--wall" => (true, rest),
        _ => (false, arguments),
    };
    let [lease, seconds, separator, program, rest @ ..] = arguments else {
        eprintln!("{USAGE}");
        return 2;
    };
    let Some(timeout) = seconds.parse().ok().filter(|_| separator == "--").map(Duration::from_secs) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let lease = match Lease::named(lease) {
        Ok(lease) => lease,
        Err(why) => {
            eprintln!("north capacity deadline: {why}");
            return 2;
        }
    };
    match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime.block_on(guard(Clock::start(lease, timeout, wall), program, rest)),
        Err(error) => {
            eprintln!("north capacity deadline: {error}");
            1
        }
    }
}

async fn guard(mut clock: Clock, program: &str, rest: &[String]) -> u8 {
    let mut child = match Command::new(program).args(rest).process_group(0).spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!("north capacity deadline: {program}: {error}");
            return 127;
        }
    };
    let group = child.id().and_then(|pid| Pid::from_raw(pid as i32));
    let send = |signal: Signal| group.map(|group| kill_process_group(group, signal));
    let mut term = signal(SignalKind::terminate()).ok();
    let mut interrupt = signal(SignalKind::interrupt()).ok();
    let mut hangup = signal(SignalKind::hangup()).ok();
    loop {
        tokio::select! {
            status = child.wait() => return status.map_or(1, exit_code),
            () = next(&mut term) => drop(send(Signal::Term)),
            () = next(&mut interrupt) => drop(send(Signal::Int)),
            () = next(&mut hangup) => drop(send(Signal::Hup)),
            () = tokio::time::sleep(POLL) => {
                if clock.expired() {
                    break;
                }
            }
        }
    }
    let waited = clock.waited();
    let report = group.map(|group| report(program, rest, clock.timeout, waited, group.as_raw_nonzero().get()));
    let _ = send(Signal::Term);
    let ended = if tokio::time::timeout(KILL_AFTER, child.wait()).await.is_ok() {
        TIMED_OUT
    } else {
        let _ = send(Signal::Kill);
        let _ = child.wait().await;
        KILLED
    };
    if let Some(report) = report {
        let (written, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || written.send(std::io::Write::write_all(&mut std::io::stderr(), report.as_bytes())));
        let _ = done.recv_timeout(REPORT_PATIENCE);
    }
    if waited.is_some() {
        attribution::record_here("capacity", Cause::Harness(Harness::Capacity), "deadline reached while waiting for a slot (exit 75)");
        NO_VERDICT
    } else {
        attribution::record_here("capacity", Cause::Harness(Harness::LeaseTimeout), "the lease's deadline expired under the command it held");
        ended
    }
}

async fn next(stream: &mut Option<Incoming>) {
    match stream {
        Some(stream) => {
            stream.recv().await;
        }
        None => std::future::pending().await,
    }
}

struct Lease {
    file: Option<PathBuf>,
    root: PathBuf,
}

impl Lease {
    fn named(argument: &str) -> Result<Self, String> {
        if argument == "-" {
            return Ok(Self { file: None, root: super::local_machine::runtime_root() });
        }
        if argument == HELD {
            let root = super::local_machine::runtime_root();
            let file = std::env::var("AGENT_CAPACITY_LEASE").ok().filter(|id| !id.is_empty()).map(|id| root.join("leases").join(format!("{id}.json")));
            return Ok(Self { file, root });
        }
        let file = PathBuf::from(argument);
        let root = file.parent().and_then(Path::parent).map(Path::to_path_buf);
        match (file.file_stem().filter(|stem| !stem.is_empty()), root) {
            (Some(_), Some(root)) => Ok(Self { file: Some(file), root }),
            _ => Err(format!("{argument:?} names no lease file; pass - for a command that holds no lease")),
        }
    }
}

struct Clock {
    lease: Lease,
    timeout: Duration,
    wall: bool,
    started: Instant,
    driven: Option<PathBuf>,
    first: Option<Expiry>,
    paused: Duration,
    queued: Duration,
    queued_since: Option<Duration>,
}

impl Drop for Clock {
    fn drop(&mut self) {
        if let Some(directory) = &self.driven {
            let _ = fs::remove_file(directory.join(format!("seen.{}", std::process::id())));
        }
    }
}

impl Clock {
    fn start(lease: Lease, timeout: Duration, wall: bool) -> Self {
        let driven = std::env::var_os(DRIVEN_CLOCK).filter(|directory| !directory.is_empty()).map(PathBuf::from);
        let first = lease.file.as_deref().and_then(Expiry::read);
        Self { lease, timeout, wall, started: Instant::now(), driven, first, paused: Duration::ZERO, queued: Duration::ZERO, queued_since: None }
    }

    fn elapsed(&self) -> Duration {
        match &self.driven {
            None => self.started.elapsed(),
            Some(directory) => fs::read_to_string(directory.join("now")).ok().and_then(|text| text.trim().parse().ok()).map_or(Duration::ZERO, Duration::from_millis),
        }
    }

    fn acknowledge(&self, now: Duration) {
        if let Some(directory) = &self.driven {
            let _ = fs::write(directory.join(format!("seen.{}", std::process::id())), now.as_millis().to_string());
        }
    }

    fn waiting(&mut self, now: Duration) -> Duration {
        let held = queued_beneath(&self.lease.root) || (self.lease.file.is_none() && frozen_beneath(&self.lease.root));
        match (self.queued_since, held) {
            (None, true) => self.queued_since = Some(now),
            (Some(since), false) => {
                self.queued += now.saturating_sub(since);
                self.queued_since = None;
            }
            _ => {}
        }
        self.queued + self.queued_since.map_or(Duration::ZERO, |since| now.saturating_sub(since))
    }

    fn expired(&mut self) -> bool {
        let elapsed = self.elapsed();
        let lease = self.lease.file.as_deref().and_then(Expiry::read);
        if let (Some(first), Some(lease)) = (self.first, lease) {
            self.paused = Duration::from_millis(lease.expires_at.saturating_sub(first.expires_at));
        }
        let waiting = self.waiting(elapsed);
        let expired = if self.wall { elapsed >= self.timeout } else { lease.is_none_or(|lease| !lease.frozen) && elapsed >= self.timeout + self.paused + waiting };
        self.acknowledge(elapsed);
        expired
    }

    fn waited(&mut self) -> Option<Duration> {
        let now = self.elapsed();
        let waited = self.paused + self.waiting(now);
        (self.wall && !waited.is_zero()).then_some(waited)
    }
}

fn queued_beneath(root: &Path) -> bool {
    beneath(&root.join("queue"), |_| true) || beneath(&root.join(SLOT_WAITS), |_| true)
}

fn frozen_beneath(root: &Path) -> bool {
    let Ok(ledger) = Ledger::open(root) else { return false };
    beneath(&root.join("leases"), |record| frozen(&ledger, record))
}

fn frozen(ledger: &Ledger, lease: &Value) -> bool {
    lease["id"].as_str().is_some_and(|id| ledger.phase(id).ok().flatten() == Some(Phase::Frozen))
}

fn beneath(directory: &Path, matches: impl Fn(&Value) -> bool) -> bool {
    let Ok(records) = fs::read_dir(directory) else { return false };
    let me = std::process::id();
    records.flatten().map(|record| record.path()).filter(|path| path.extension().is_some_and(|extension| extension == "json")).filter_map(|path| serde_json::from_slice::<Value>(&fs::read(path).ok()?).ok()).any(|record| matches(&record) && wrapper(&record).is_some_and(|pid| descends(pid, me)))
}

fn wrapper(record: &Value) -> Option<u32> {
    record["wrapperPid"].as_u64().and_then(|pid| u32::try_from(pid).ok())
}

fn descends(mut pid: u32, ancestor: u32) -> bool {
    for _ in 0..ANCESTRY_LIMIT {
        if pid == ancestor {
            return true;
        }
        let Some(parent) = parent_of(pid).filter(|parent| *parent != 0) else { return false };
        pid = parent;
    }
    false
}

fn parent_of(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(") ")?.1.split(' ').nth(1)?.parse().ok()
}

#[derive(Clone, Copy)]
struct Expiry {
    expires_at: u64,
    frozen: bool,
}

impl Expiry {
    fn read(path: &Path) -> Option<Self> {
        let lease = serde_json::from_slice::<Value>(&fs::read(path).ok()?).ok()?;
        let ledger = path.parent().and_then(Path::parent).and_then(|root| Ledger::open(root).ok());
        Some(Self { expires_at: lease["expiresAt"].as_u64()?, frozen: ledger.is_some_and(|ledger| frozen(&ledger, &lease)) })
    }
}

fn exit_code(status: ExitStatus) -> u8 {
    status.code().or_else(|| status.signal().map(|signal| 128 + signal)).and_then(|code| u8::try_from(code).ok()).unwrap_or(1)
}

fn report(program: &str, rest: &[String], timeout: Duration, waited: Option<Duration>, leader: i32) -> String {
    let command = std::iter::once(program).chain(rest.iter().map(String::as_str)).collect::<Vec<_>>().join(" ");
    let headline = match waited {
        Some(waited) => format!("north capacity deadline: {command} held its slot past its {} s deadline, {} s of it waiting for capacity, so it ends with no verdict (exit {NO_VERDICT}); still running:", timeout.as_secs(), waited.as_secs()),
        None => format!("north capacity deadline: {command} exceeded its {} s deadline; still running:", timeout.as_secs()),
    };
    format!("{headline}\n{}", super::process_tree::render(Path::new("/proc"), leader))
}

/// A wait for a build host's slot that a deadline above this process counts as waiting for capacity, as it counts this host's capacity queue; it ends when dropped, and a record left by a killed process names a pid no deadline descends from.
pub struct SlotWait(Option<PathBuf>);

impl SlotWait {
    pub fn begin(root: &Path) -> Self {
        let directory = root.join(SLOT_WAITS);
        if fs::create_dir_all(&directory).is_err() {
            return Self(None);
        }
        for record in fs::read_dir(&directory).into_iter().flatten().flatten() {
            let path = record.path();
            if path.file_stem().and_then(|stem| stem.to_str()).is_some_and(|pid| !Path::new("/proc").join(pid).exists()) {
                let _ = fs::remove_file(path);
            }
        }
        let me = std::process::id();
        let file = directory.join(format!("{me}.json"));
        Self(fs::write(&file, serde_json::json!({ "wrapperPid": me }).to_string()).is_ok().then_some(file))
    }

    pub fn end(&mut self) {
        if let Some(file) = self.0.take() {
            let _ = fs::remove_file(file);
        }
    }
}

impl Drop for SlotWait {
    fn drop(&mut self) {
        self.end();
    }
}
