//! `north depbox fetch|run|serve -- COMMAND...`: runs the code a dependency brings (build scripts, proc macros, test binaries, install scripts) in a bubblewrap namespace with an empty home, runtime directory and secrets directory, where the checkout and the package caches are the only writable paths (cargo's extracted crate sources only in `fetch`) and the toolchain directories of home are read-only; `run` has no network, `fetch` shares it for installs and fetches. A call already inside a sandbox of the same mode, or a `serve` inside `fetch`, runs its command directly, so a shim or land check nested in depbox enters no second sandbox.
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use north_base::platform::session_scope::REMOVAL_ROOTS;
use north_base::store_pins;
use sha2::{Digest, Sha256};

use super::carry::{self, Boundary};
use super::depbox_broker;
use super::depbox_check;
use super::depbox_mode::Mode;
use super::dev_shell;
use super::effects::Host;
use super::gate::{self, LEASED};

const USAGE: &str = "usage: north depbox fetch|run|serve|check -- <command> [args...]\n  fetch  network shared, for installs and fetches\n  run    no network, for builds and tests\n  serve  fetch's sandbox in a scope under app.slice, for a server Tom plays against\n  check  a land check's command, whose programs keep in depbox the variables it sets and its own scratch directory";
pub const MARK: &str = "DEPBOX";
const ADMITTED: &str = "DEPBOX_ADMITTED";
const ROOTED: &str = "DEPBOX_ROOTED";
const WORKER_SANDBOXED: &str = "NORTH_WORKER_SANDBOXED";
const FETCHED: &str = ".local/state/depbox/cargo-fetched";
const UNSHARE: &str = "/run/current-system/sw/bin/unshare";
const SYSTEMD_RUN: &str = "/run/current-system/sw/bin/systemd-run";
const NORTH_HAND_OFF: &str = "/.north-hand-off";
const WORKER_SANDBOX: &str = "--worker-sandbox";
const HAND_OFF: &str = "--hand-off";
const NIX_CACHE: &str = ".cache/nix";
pub const CACHES: [&str; 4] = [".bun/install/cache", ".cargo/registry", ".cargo/git", NIX_CACHE];
pub const BUILD_CACHES: [&str; 2] = [".cache/sccache", ".cache/north/head-north"];
pub const CRATE_SOURCES: [&str; 2] = [".cargo/registry/src", ".cargo/git/checkouts"];
pub const TRUSTED_BUILDS: &str = ".local/state/north/head-north";
pub const READS: [&str; 15] = [
    ".cargo/bin", ".rustup", ".gitconfig", ".config/git", ".nix-profile", ".local/bin", ".local/share/north", ".local/state/north/runtimes", ".local/state/north/dev-shells", ".local/state/nix/profile", ".local/state/nix/profiles", ".local/lib/firn/cli", "code/nixos-config/pins", "code/north/pins", TRUSTED_BUILDS,
];

pub fn run(arguments: &[String], host: &Host) -> u8 {
    if let [word, marker, command @ ..] = arguments
        && word == "check"
        && marker == "--"
    {
        return depbox_check::run(command);
    }
    if let Some(inside) = std::env::var(MARK).ok().filter(|value| !value.is_empty()) {
        let (mode, top) = inside.split_once(':').unwrap_or((&inside, ""));
        if let [word, marker, command @ ..] = arguments
            && (word == mode || (word == "serve" && mode == "fetch"))
            && marker == "--"
            && let Some((program, rest)) = command.split_first()
        {
            return exec(Command::new(program).args(rest), program);
        }
        eprintln!("depbox: already inside the depbox {mode} sandbox of {top}; run the command directly");
        return 2;
    }
    let north = std::env::current_exe().unwrap_or_else(|_| north_base::platform::north_binary::north_binary());
    if std::env::var_os(WORKER_SANDBOXED).is_some_and(|value| !value.is_empty()) {
        return exec(Command::new(&north).args(["--worker-sandbox", "--outside", "--"]).arg(&north).arg("depbox").args(arguments), "north --worker-sandbox --outside");
    }
    if let [word, marker, command @ ..] = arguments
        && word == "serve"
        && marker == "--"
        && !command.is_empty()
    {
        return serve(&north, command);
    }
    if std::env::var_os(ADMITTED).is_none() {
        let seeded = Command::new(&north).args(["lane", "seed"]).env_remove("CARGO_TARGET_DIR").status();
        if let Some(code) = failed(seeded) {
            return code;
        }
        let words: Vec<String> = std::iter::once("depbox".to_owned()).chain(arguments.iter().cloned()).collect();
        if let Some(class) = gate::lease_class(&words, host) {
            let mut leased = Command::new(&north);
            leased.env(ADMITTED, "1").args(["capacity", "host", "run", "--class", class.name(), "--owner", &gate::owner(), "--timeout-seconds", "3600", "--"]).arg(&north).arg("depbox").args(arguments);
            return exec(&mut leased, "north capacity host run");
        }
    }
    let (mode, command) = match arguments {
        [mode, marker, command @ ..] if marker == "--" && !command.is_empty() && let Some(mode) = Mode::parse(mode) => (mode, command),
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    if std::env::var_os(ROOTED).is_none()
        && let Some(code) = rooted(command)
    {
        return code;
    }
    if !owns_pid_namespace() {
        return exec(Command::new(UNSHARE).env(ROOTED, "1").args(["--user", "--map-current-user", "--pid", "--fork", "--kill-child=KILL", "--mount-proc"]).arg(&north).arg("depbox").args(arguments), UNSHARE);
    }
    match Sandbox::here(mode) {
        Ok(sandbox) => sandbox.enter(command),
        Err((code, message)) => {
            eprintln!("depbox: {message}");
            code
        }
    }
}

/// Runs `command` in the `fetch` sandbox inside a scope of its own under app.slice, for a server Tom plays against: outside the agent slice's weight and quota, its CPU pressure is the seat pressure that holds batch work, and play mode, which stops and freezes only leases and agent units, leaves it running (north#1664). Started admitted, so the lease gate never moves it into a lease scope; `systemd-run` by its system path with the real runtime directory and no bus address of the caller's. The scope moves no process out of the broker child's process group, which the broker kills when its client hangs up, and `unshare --kill-child` takes the sandbox with it, so the server ends with the call that started it.
fn serve(north: &Path, command: &[String]) -> u8 {
    let seeded = Command::new(north).args(["lane", "seed"]).env_remove("CARGO_TARGET_DIR").status();
    if let Some(code) = failed(seeded) {
        return code;
    }
    let unit = format!("--unit=north-serve-{}", std::process::id());
    let mut scoped = Command::new(SYSTEMD_RUN);
    scoped
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env("XDG_RUNTIME_DIR", format!("/run/user/{}", rustix::process::getuid().as_raw()))
        .env(ADMITTED, "1")
        .args(["--user", "--scope", "--quiet", "--collect", "--expand-environment=no", "--slice=app.slice", &unit, "--"])
        .arg(north)
        .args(["depbox", "fetch", "--"])
        .args(command);
    exec(&mut scoped, SYSTEMD_RUN)
}

/// Makes the dev shell root `command` would enter in the sandbox, here where the roots directory can be written, because the sandbox binds it read-only; the exit code when that fails, so the command never starts without its shell.
fn rooted(command: &[String]) -> Option<u8> {
    if gate::finds_real(&command[0], &command[1..]) {
        return None;
    }
    let code = dev_shell::prepare_root(command);
    (code != 0).then(|| {
        eprintln!("depbox: {} did not run: the dev shell of this checkout has no root and making one failed (exit {code})", command[0]);
        code
    })
}

/// What a sandbox binds of this host: the checkout, the same checkout again at its project's stable sandbox path (so every lane of a project builds into one `target` path that cargo's fingerprints accept), the shared git directory and home's caches and toolchains.
struct Sandbox {
    mode: Mode,
    top: PathBuf,
    sandbox: PathBuf,
    home: PathBuf,
    named_home: PathBuf,
    runtime: PathBuf,
    arguments: Vec<OsString>,
    binds: Vec<PathBuf>,
    hand_off: Option<Vec<PathBuf>>,
    carried: Vec<String>,
    scratch: Option<PathBuf>,
    held: Option<OwnedFd>,
}

impl Sandbox {
    fn here(mode: Mode) -> Result<Self, (u8, String)> {
        let top = git(&["rev-parse", "--show-toplevel"]).and_then(|top| std::fs::canonicalize(top).ok()).ok_or((2, "run inside a git checkout".to_owned()))?;
        let named_home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let home = std::fs::canonicalize(&named_home).map_err(|error| (1, format!("HOME {}: {error}", named_home.display())))?;
        if top == Path::new("/") || top == home {
            return Err((2, format!("refusing to expose {}", top.display())));
        }
        let common = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).and_then(|common| std::fs::canonicalize(common).ok()).ok_or((2, "the checkout has no git directory".to_owned()))?;
        let sandbox = home.join("code").join(project(&home.join("code"), &common)).join("sandbox");
        let runtime = PathBuf::from(format!("/run/user/{}", rustix::process::getuid().as_raw()));
        let mut box_ = Self { mode, top: top.clone(), sandbox: sandbox.clone(), home: home.clone(), named_home: named_home.clone(), runtime: runtime.clone(), arguments: Vec::new(), binds: vec![top, sandbox, common], hand_off: std::env::var(REMOVAL_ROOTS).ok().and_then(|roots| serde_json::from_str(&roots).ok()), carried: Vec::new(), scratch: None, held: None };
        box_.add(&["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs"]);
        box_.arguments.push(runtime.into());
        box_.add(&["--tmpfs"]);
        box_.arguments.push(home.clone().into());
        if Path::new("/run/secrets.d").is_dir() {
            box_.add(&["--tmpfs", "/run/secrets.d"]);
        }
        if named_home != home {
            box_.add(&["--tmpfs"]);
            box_.arguments.push(named_home.into());
        }
        for alias in aliases(&home) {
            box_.add(&["--tmpfs"]);
            box_.arguments.push(alias.into());
        }
        box_.take_check();
        box_.bind_caches()?;
        for path in READS.iter().map(|path| home.join(path)).filter(|path| path.exists()) {
            box_.read(path);
        }
        if let Some(view) = std::env::var(carry::LAND_STORE_VIEW).ok().filter(|view| mode == Mode::Run && !view.is_empty()) {
            for entry in store_entries(&box_.top, &home, &view)? {
                box_.bind("--ro-bind", &entry, &entry);
                box_.binds.push(entry);
            }
        }
        let live = home.join(".local/state/north/current");
        if let Ok(target) = std::fs::read_link(&live) {
            box_.bind("--symlink", &target, &live);
            box_.binds.push(resolved(&live));
            box_.binds.push(live);
        }
        Ok(box_)
    }

    /// Binds the package caches writable, except nix's in `run`, which is a scratch directory of its own because a dirty tree makes the dev shell evaluate inside the sandbox and a test that wrote the shared fetcher cache corrupted what every later dev shell reads (north#1628), and in `run` the build caches too, with cargo's extracted crate sources read-only inside them, since only `fetch`, which runs no build script, extracts them and a later build outside depbox compiles them; and makes the directory of the north builds head-north trusts, so a sandbox binds it read-only among the reads and keeps its own builds in the shared cache instead.
    fn bind_caches(&mut self) -> Result<(), (u8, String)> {
        let run = self.mode == Mode::Run;
        let (builds, sources): (&[&str], &[&str]) = if run { (&BUILD_CACHES, &CRATE_SOURCES) } else { (&[], &[]) };
        for (flag, directory) in CACHES.iter().chain(builds).map(|directory| ("--bind", directory)).chain(sources.iter().map(|directory| ("--ro-bind", directory))) {
            let directory = self.home.join(directory);
            std::fs::create_dir_all(&directory).map_err(|error| (1, format!("{}: {error}", directory.display())))?;
            if run && directory.ends_with(NIX_CACHE) {
                self.arguments.extend([OsString::from("--tmpfs"), directory.clone().into()]);
            } else {
                self.bind(flag, &directory, &directory);
            }
            self.binds.push(directory);
        }
        let _ = std::fs::create_dir_all(self.home.join(TRUSTED_BUILDS));
        Ok(())
    }

    /// Takes from the gate the variables a land check set for this program, past depbox's own control variables, and binds the check's scratch directory through the descriptor that checked it, so no link swapped in between is followed.
    fn take_check(&mut self) {
        let carried = std::env::var(depbox_check::CARRY).unwrap_or_default();
        let scratch = std::env::var_os(depbox_check::SCRATCH).map(PathBuf::from).filter(|_| carried.lines().any(|name| name == depbox_check::SCRATCH)).and_then(|path| depbox_check::scratch(&path).map(|directory| (path, directory)));
        if let Some((path, directory)) = scratch {
            self.arguments.extend([OsString::from("--bind-fd"), OsString::from(directory.as_raw_fd().to_string()), path.clone().into()]);
            self.binds.push(path.clone());
            self.scratch = Some(path);
            self.held = Some(directory);
        }
        self.carried = carried.lines().filter(|name| *name != depbox_check::SCRATCH && depbox_check::carryable(name)).map(str::to_owned).collect();
    }

    /// Binds `path` read-only at its own place and, when a link leads elsewhere, at its resolved place too, so a program whose path resolves through the link is still there.
    fn read(&mut self, path: PathBuf) {
        let real = resolved(&path);
        self.bind("--ro-bind", &path, &path);
        if real != path {
            self.bind("--ro-bind", &real, &real);
        }
        self.binds.extend([real, path]);
    }

    fn add(&mut self, words: &[&str]) {
        self.arguments.extend(words.iter().map(OsString::from));
    }

    fn bind(&mut self, flag: &str, source: &Path, destination: &Path) {
        self.arguments.extend([OsString::from(flag), source.into(), destination.into()]);
    }

    /// Whether a program at `path` is still there inside the sandbox, which hides /tmp, the runtime directory, home and the secrets directory apart from what it binds.
    fn visible(&self, path: &Path) -> bool {
        self.binds.iter().any(|bind| path.starts_with(bind)) || ![Path::new("/tmp"), &self.runtime, &self.home, &self.named_home, Path::new("/run/secrets.d")].iter().any(|hidden| path.starts_with(hidden)) && !depbox_broker::hides(path)
    }

    fn enter(mut self, command: &[String]) -> u8 {
        let _held = self.held.take();
        let Some(bwrap) = on_path("bwrap") else {
            eprintln!("depbox: bwrap not found on PATH");
            return 1;
        };
        let Some(program) = on_path(&command[0]) else {
            eprintln!("depbox: {}: command not found", command[0]);
            return 127;
        };
        if !(self.visible(&std::path::absolute(&program).unwrap_or_else(|_| program.clone())) && self.visible(&resolved(&program))) {
            let binds: Vec<String> = self.binds.iter().map(|bind| bind.display().to_string()).collect();
            eprintln!("depbox: {} is hidden inside the sandbox; under /tmp, /run/user and the home directory it sees only {}", program.display(), binds.join(" "));
            return 2;
        }
        let fetched = self.home.join(FETCHED);
        let lock = fingerprint(&self.top.join("Cargo.lock"));
        if self.mode == Mode::Run && lock.as_ref().is_some_and(|lock| !fetched.join(lock).exists()) && gate::compiles_rust(command) {
            self.fetch_crates();
        }
        let target = self.top.join("target");
        if let Some(chosen) = std::env::var_os("CARGO_TARGET_DIR").filter(|chosen| !chosen.is_empty())
            && resolved(Path::new(&chosen)) != target
            && self.copied_tree_target().is_none()
        {
            eprintln!("depbox: ignoring CARGO_TARGET_DIR {}; building in {}", chosen.to_string_lossy(), target.display());
        }
        let records = self.mode == Mode::Fetch && Path::new(&command[0]).file_name() == Some(OsStr::new("cargo"));
        let lock_path = self.top.join("Cargo.lock");
        let mut bubblewrap = self.command(&bwrap, command);
        let Some(lock) = lock.filter(|_| records) else { return exec(&mut bubblewrap, "bwrap") };
        let before = std::fs::read_to_string(&lock_path).ok();
        let code = failed(bubblewrap.status()).unwrap_or(0);
        if let Some(before) = before.filter(|before| std::fs::read_to_string(&lock_path).ok().as_ref() != Some(before))
            && !hold_floor(&lock_path, &before)
        {
            return 1;
        }
        if code == 0 && let Err(error) = std::fs::create_dir_all(&fetched).and_then(|()| std::fs::write(fetched.join(&lock), "")) {
            eprintln!("depbox: {}: {error}", fetched.join(lock).display());
            return 1;
        }
        code
    }

    /// Fetches the crates of a Cargo.lock this host never fetched, in a `fetch` sandbox of its own, before a `run` sandbox without network compiles against it.
    fn fetch_crates(&self) {
        eprintln!("depbox: Cargo.lock in {} was never fetched on this host; fetching its crates first", self.top.display());
        let north = std::env::current_exe().unwrap_or_else(|_| north_base::platform::north_binary::north_binary());
        let fetched = Command::new(north).args(["depbox", "fetch", "--", "cargo", "fetch", "--locked"]).env(ADMITTED, "1").current_dir(&self.top).status();
        if let Some(code) = failed(fetched) {
            eprintln!("depbox: cargo fetch --locked exited {code}; the build runs with the crates this host has");
        }
    }

    /// The bubblewrap call that runs `command` with the checkout bound at both paths, the environment cleared to the carried variables and the working directory at its place under the sandbox path.
    fn command(mut self, bwrap: &Path, command: &[String]) -> Command {
        let (top, sandbox) = (self.top.clone(), self.sandbox.clone());
        self.bind("--bind", &top, &top);
        self.bind("--bind", &top, &sandbox);
        let common = self.binds[2].clone();
        self.bind("--ro-bind", &common, &common);
        self.arguments.extend(depbox_broker::overlay(&top, &sandbox));
        self.add(&["--unshare-pid", "--unshare-ipc"]);
        if self.mode == Mode::Run {
            self.add(&["--unshare-net"]);
        }
        self.add(&["--die-with-parent", "--new-session", "--clearenv"]);
        self.set_check();
        self.set(MARK, OsString::from(format!("{}:{}", self.mode.name(), top.display())));
        if std::env::var_os(ADMITTED).is_some() || gate::in_lease() {
            self.set(LEASED, OsString::from("1"));
        }
        let boundary = if self.mode == Mode::Run { Boundary::Sandbox } else { Boundary::Fetch };
        for name in carry::names(boundary) {
            if let Some(value) = std::env::var_os(name).filter(|value| !value.is_empty()) {
                self.set(name, value);
            }
        }
        let target = sandbox.join(self.copied_tree_target().unwrap_or_else(|| PathBuf::from("target")));
        self.set("CARGO_TARGET_DIR", target.clone().into());
        let hand_off = self.hand_off.take();
        let mut hand_off_program = None;
        if let Some(mut roots) = hand_off {
            roots.push(target);
            if top.join("node_modules").is_dir() {
                roots.push(sandbox.join("node_modules"));
            }
            self.set(REMOVAL_ROOTS, serde_json::to_string(&roots).unwrap_or_else(|_| "[]".to_owned()).into());
            let north = std::env::current_exe().unwrap_or_else(|_| north_base::platform::north_binary::north_binary());
            hand_off_program = Some(if self.visible(&north) { north.into_os_string() } else { self.bind("--ro-bind", &north, Path::new(NORTH_HAND_OFF)); OsString::from(NORTH_HAND_OFF) });
        }
        let here = std::env::current_dir().and_then(std::fs::canonicalize).unwrap_or_else(|_| top.clone());
        let directory = here.strip_prefix(&top).map_or(here.clone(), |relative| sandbox.join(relative));
        self.arguments.extend([OsString::from("--chdir"), directory.into(), OsString::from("--")]);
        let mut bubblewrap = Command::new(bwrap);
        bubblewrap.args(&self.arguments);
        if let Some(program) = hand_off_program {
            bubblewrap.arg(program).args([WORKER_SANDBOX, HAND_OFF, "--"]);
        }
        bubblewrap.args(command);
        bubblewrap
    }

    /// The target, relative to the checkout, of a tree copied into the checkout's own build output (a fails-first or mutant runner's tree, which has no git directory and so names this checkout as its top), when an absolute CARGO_TARGET_DIR places it below `target/`: building that copy in `target` itself wrote an older or mutated tree's libraries where the checkout's next build took them as fresh (north#1632), and a target anywhere else would let a lane grow a target of its own.
    fn copied_tree_target(&self) -> Option<PathBuf> {
        let chosen = PathBuf::from(std::env::var_os("CARGO_TARGET_DIR").filter(|chosen| !chosen.is_empty())?);
        let below = resolved(&chosen).strip_prefix(self.top.join("target")).ok()?.to_path_buf();
        let named = below.components().all(|part| matches!(part, Component::Normal(_)));
        (chosen.is_absolute() && named && !below.as_os_str().is_empty()).then(|| Path::new("target").join(below))
    }

    fn set_check(&mut self) {
        for name in std::mem::take(&mut self.carried) {
            if let Some(value) = std::env::var_os(&name) {
                self.set(&name, value);
            }
        }
        if let Some(scratch) = self.scratch.take() {
            self.set(depbox_check::SCRATCH, scratch.into());
        }
    }

    fn set(&mut self, name: &str, value: OsString) {
        self.arguments.extend([OsString::from("--setenv"), OsString::from(name), value]);
    }
}

/// The other paths where `home` shows up: one directory can sit at two paths (two mounts of one btrfs subvolume put `/home/USER` also at `/nix/USER`), and the read-only bind of `/` would carry the second one into the sandbox with the logins under it.
pub fn aliases(home: &Path) -> Vec<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let identity = |path: &Path| std::fs::metadata(path).ok().map(|metadata| (metadata.dev(), metadata.ino()));
    let Some(own) = identity(home) else { return Vec::new() };
    ["/nix", "/home", "/mnt", "/srv", "/var", "/media"].iter().flat_map(|root| std::fs::read_dir(root).into_iter().flatten().flatten().map(|entry| entry.path())).filter(|path| path != home && !path.is_symlink() && identity(path) == Some(own)).collect()
}

/// The store entries the checkout's own HEAD pins, each a link-free directory below a `*-build-inputs` folder of home's `.local/share`, or the refusal naming the first entry that is not.
fn store_entries(top: &Path, home: &Path, view: &str) -> Result<Vec<PathBuf>, (u8, String)> {
    let data = home.join(".local/share");
    let head = store_pins::viewed_commit(top, view).map_err(|why| (1, format!("refusing the run: {why}")))?;
    let entries = store_pins::pinned_store_entries(top, &head, home);
    for entry in &entries {
        let folder = entry.strip_prefix(&data).ok().and_then(|below| below.components().next()).and_then(|first| first.as_os_str().to_str()).is_some_and(|first| first.ends_with("-build-inputs"));
        let linked = std::fs::canonicalize(entry).ok().as_ref() != Some(entry);
        if !folder || linked || !entry.is_dir() {
            return Err((1, format!("refusing the run: {} pins store entry {}, which is not a link-free directory below a *-build-inputs folder of {}", top.display(), entry.display(), data.display())));
        }
    }
    Ok(entries)
}

/// The project a git common directory belongs to: the directory directly under `code` that holds it, so `code/<project>/<checkout>/.git` and a lander candidate's bare mirror `code/<project>/trusted/repo.git` both name `<project>`; outside `code`, a `.git` names its checkout's parent and a bare common directory its own name.
fn project(code: &Path, common: &Path) -> OsString {
    if let Some(first) = common.strip_prefix(code).ok().and_then(|below| below.components().next()) {
        return first.as_os_str().to_os_string();
    }
    let container = if common.file_name() == Some(OsStr::new(".git")) { common.parent().and_then(Path::parent) } else { None };
    container.unwrap_or(common).file_name().map(OsStr::to_os_string).unwrap_or_default()
}

/// Whether this process sees itself under its own pid in /proc; a process in a pid namespace whose /proc belongs to another needs a namespace of its own before bubblewrap can mount one.
/// Whether a Cargo.lock a fetch-mode cargo command rewrote keeps every entry it resolved at least 7 days old; `north land scan dep-floor` restores `before` and names the young entries when not.
fn hold_floor(lock: &Path, before: &str) -> bool {
    use std::io::Write as _;
    let north = std::env::current_exe().unwrap_or_else(|_| north_base::platform::north_binary::north_binary());
    let child = Command::new(north).args(["land", "scan", "dep-floor"]).arg(lock).stdin(std::process::Stdio::piped()).spawn();
    let Ok(mut child) = child else {
        eprintln!("depbox: cannot start north land scan dep-floor; {} keeps what the command resolved", lock.display());
        return false;
    };
    let _ = child.stdin.take().map(|mut stdin| stdin.write_all(before.as_bytes()));
    child.wait().is_ok_and(|status| status.success())
}

fn owns_pid_namespace() -> bool {
    std::fs::read_to_string("/proc/self/stat").ok().and_then(|stat| stat.split_whitespace().next()?.parse::<u32>().ok()) == Some(std::process::id())
}

fn fingerprint(lock: &Path) -> Option<String> {
    let digest = Sha256::digest(std::fs::read(lock).ok()?);
    Some(digest[..8].iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    }))
}

fn git(arguments: &[&str]) -> Option<String> {
    let output = Command::new("git").args(arguments).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim_end_matches('\n').to_owned())
}

fn on_path(program: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let runnable = |path: &Path| std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0);
    if program.contains('/') {
        return runnable(Path::new(program)).then(|| PathBuf::from(program));
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|directory| directory.join(program)).find(|candidate| runnable(candidate))
}

/// `path` with every link resolved, its missing tail kept as written.
pub fn resolved(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut existing = absolute.as_path();
    let mut tail = Vec::new();
    loop {
        if let Ok(real) = std::fs::canonicalize(existing) {
            return tail.iter().rev().fold(real, |path, part| path.join(part));
        }
        let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else { return absolute };
        tail.push(name.to_owned());
        existing = parent;
    }
}

fn failed(status: std::io::Result<std::process::ExitStatus>) -> Option<u8> {
    use std::os::unix::process::ExitStatusExt;
    match status {
        Ok(status) if status.success() => None,
        Ok(status) => Some(status.code().map_or_else(|| 128 + status.signal().unwrap_or(0) as u8, |code| code as u8)),
        Err(error) => {
            eprintln!("depbox: {error}");
            Some(126)
        }
    }
}

fn exec(command: &mut Command, program: &str) -> u8 {
    let error = command.exec();
    eprintln!("depbox: {program}: {error}");
    if error.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }
}

#[cfg(test)]
#[path = "depbox_tests.rs"]
mod tests;
