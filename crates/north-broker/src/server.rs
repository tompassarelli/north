use std::collections::HashMap;
use std::io::Read;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use north_foundation::foundation::clock::Timestamp;
use north_foundation::foundation::socket_peer;
use north_base::platform::session_scope;
use north_base::platform::broker_wire::{Request, Response, read_request, write_response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::credentials::Source;
use crate::github::{Minted, Minter, app};
use crate::policy::{Caller, Child, Permissions, Policy, Rules};
use crate::proxy::{Provider, providers, split};

const REUSE_MARGIN: i64 = 300;
const LONGEST_VALIDITY: i64 = 3300;
const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
const MAX_CONNECTIONS: usize = 64;
const MAX_PER_UID: usize = 16;

#[derive(Clone, Debug, Eq, PartialEq)]
/// A caller as the broker read it at accept, through the pidfd the socket gave, its process still alive after the last read. `lane_only`: the caller runs in the scope of a lane-only session (DeepSeek's harnesses), read from its cgroup, which the session cannot change; such a session's code is not trusted with a GitHub token or a cloud call (south#104). `no_new_privs`: its NoNewPrivs flag is set or could not be read, which keeps the lander App from it. `unit`: the service or scope its cgroup names, for the log.
pub struct Peer {
    pub uid: u32,
    pub pid: i32,
    pub lane_only: bool,
    pub no_new_privs: bool,
    pub unit: String,
}

/// What a listener answers: `Open` the whole broker, `Typed` only the requests whose every field the broker reads as a value (a token ask, an inspect), never a cloud call forwarded as plain HTTP.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Surface {
    Open,
    Typed,
}

#[derive(Default)]
struct State {
    held: HashMap<String, Held>,
    reused: HashMap<String, String>,
}

struct Held {
    uid: u32,
    app: String,
    minted: Minted,
}

struct Ending {
    signing: Arc<AtomicBool>,
    active: Arc<AtomicUsize>,
    born: Instant,
    last: Arc<AtomicU64>,
}

impl Drop for Ending {
    fn drop(&mut self) {
        self.last.store(since(self.born), Ordering::SeqCst);
        self.signing.store(false, Ordering::SeqCst);
        self.active.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct Broker {
    policy: Policy,
    minter: Minter,
    providers: Vec<Provider>,
    state: Mutex<State>,
    slots: Mutex<HashMap<u32, usize>>,
    active: Arc<AtomicUsize>,
    born: Instant,
    last: Arc<AtomicU64>,
    signing: Arc<AtomicBool>,
}

impl Broker {
    pub fn new(policy: Policy, source: Source) -> Self {
        Self::with(policy, Minter::new(source), providers())
    }

    pub fn with(policy: Policy, minter: Minter, providers: Vec<Provider>) -> Self {
        Self { policy, minter, providers, state: Mutex::default(), slots: Mutex::default(), active: Arc::default(), born: Instant::now(), last: Arc::default(), signing: Arc::default() }
    }

    /// How long it has gone without a request, or None while one is in flight.
    pub fn idle(&self) -> Option<Duration> {
        (self.active.load(Ordering::SeqCst) == 0).then(|| Duration::from_millis(since(self.born).saturating_sub(self.last.load(Ordering::SeqCst))))
    }

    pub fn serve(self: &Arc<Self>, listener: &UnixListener, surface: Surface) {
        for stream in listener.incoming() {
            let Ok(stream) = stream else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            let Some(caller) = peer(&stream) else {
                let _ = write_response(&stream, &Response::refusal(403, "the broker could not hold the caller by a pidfd from the socket, or the caller has exited"));
                continue;
            };
            if self.policy.caller(caller.uid).is_none() {
                log(&caller, "-", "", "refused: no policy for this uid");
                let _ = write_response(&stream, &Response::refusal(403, &format!("uid {} has no broker policy", caller.uid)));
                continue;
            }
            if !self.admit(caller.uid) {
                let _ = write_response(&stream, &Response::refusal(503, "too many open connections"));
                continue;
            }
            let (broker, served, uid) = (Arc::clone(self), stream.try_clone(), caller.uid);
            let spawned = std::thread::Builder::new().spawn(move || {
                broker.connection(&stream, &caller, surface);
                broker.release(uid);
            });
            if spawned.is_err() {
                self.release(uid);
                if let Ok(stream) = served {
                    let _ = write_response(&stream, &Response::refusal(503, "the broker has no thread to answer with"));
                }
            }
        }
    }

    fn admit(&self, uid: u32) -> bool {
        let mut slots = self.slots.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (total, mine) = (slots.values().sum::<usize>(), slots.get(&uid).copied().unwrap_or(0));
        if total >= MAX_CONNECTIONS || mine >= MAX_PER_UID {
            return false;
        }
        slots.insert(uid, mine + 1);
        true
    }

    fn release(&self, uid: u32) {
        let mut slots = self.slots.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(count) = slots.get_mut(&uid) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                slots.remove(&uid);
            }
        }
    }

    fn connection(&self, stream: &UnixStream, caller: &Peer, surface: Surface) {
        self.active.fetch_add(1, Ordering::SeqCst);
        let answer = match read_request(Deadline { stream, until: Instant::now() + REQUEST_DEADLINE }) {
            Ok(request) => self.handle_on(surface, caller, &request, Timestamp::now().unix_seconds()),
            Err(error) => Response::refusal(400, &format!("unreadable request: {error}")),
        };
        let _ = write_response(stream, &answer);
        self.last.store(since(self.born), Ordering::SeqCst);
        self.active.fetch_sub(1, Ordering::SeqCst);
    }

    pub fn handle_on(&self, surface: Surface, peer: &Peer, request: &Request, now: i64) -> Response {
        let Some(caller) = self.policy.caller(peer.uid) else {
            log(peer, "-", &format!("{:?}", route(&request.target)), "refused: no policy for this uid");
            return Response::refusal(403, &format!("uid {} has no broker policy", peer.uid));
        };
        if peer.lane_only {
            log(peer, "-", &format!("{:?}", route(&request.target)), "refused: a lane-only session");
            return Response::refusal(403, "the broker answers no lane-only session");
        }
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let (answer, what) = match (request.method.as_str(), request.target.as_str()) {
            ("POST", "/github/token") => self.github_token(peer, caller, &body, now),
            ("POST", "/github/inspect") => (self.inspect(peer, &body), "github inspect".to_owned()),
            ("POST", "/github/child") => self.github_child(peer, caller, &body, now),
            (_, target) if surface == Surface::Typed => (Response::refusal(404, "this socket answers token and inspect requests only"), format!("{:?}", route(target))),
            ("POST", "/owner/login") => (self.owner_login(peer, caller), "owner login".to_owned()),
            (_, target) => self.proxy(caller, request, target),
        };
        let verdict = if answer.status / 100 == 2 { "granted".to_owned() } else { format!("refused: {}", error_of(&answer)) };
        log(peer, &what, "", &verdict);
        answer
    }

    fn github_token(&self, peer: &Peer, caller: &Caller, body: &Value, now: i64) -> (Response, String) {
        let app_name = body["app"].as_str().unwrap_or_default();
        let repositories: Vec<String> = body["repositories"].as_array().into_iter().flatten().filter_map(|name| name.as_str().map(str::to_owned)).collect();
        let permissions: Permissions = body["permissions"].as_object().into_iter().flatten().filter_map(|(name, level)| Some((name.clone(), level.as_str()?.to_owned()))).collect();
        let valid_for = body["valid_for"].as_i64().unwrap_or(0);
        let what = format!("github token app={app_name:?} repositories={repositories:?} permissions={permissions:?} valid_for={valid_for}");
        let granted = (|| {
            let Some(application) = app(app_name) else { return Err((400, format!("unknown app {app_name:?}"))) };
            if !(0..=LONGEST_VALIDITY).contains(&valid_for) {
                return Err((400, format!("valid_for {valid_for} is outside 0 to {LONGEST_VALIDITY} seconds")));
            }
            if app_name == "lander" && peer.no_new_privs {
                return Err((403, format!("the lander App goes only to a caller without NoNewPrivs; uid {} runs with it set", peer.uid)));
            }
            let ceiling = caller.github.get(app_name).ok_or_else(|| (403, format!("uid {} may not receive {app_name} tokens", peer.uid)))?;
            let scope = ceiling.scope(app_name, &repositories, &permissions).map_err(|why| (403, why))?;
            let key = format!("{}|{app_name}|{}|{:?}", peer.uid, scope.repositories.join(","), scope.permissions);
            if let Some(minted) = self.reuse(&key, now, valid_for) {
                return Ok(minted);
            }
            let minted = self.minter.mint(application, &scope, ceiling, valid_for, now)?;
            self.remember(&key, peer.uid, app_name, &minted, now);
            Ok(minted)
        })();
        match granted {
            Ok(minted) => (Response::json(200, &grant_json(&minted, true)), what),
            Err((status, why)) => (Response::refusal(status, &why), what),
        }
    }

    fn owner_login(&self, peer: &Peer, caller: &Caller) -> Response {
        if peer.no_new_privs {
            return Response::refusal(403, &format!("the owner's sign-in opens only for a caller without NoNewPrivs; uid {} runs with it set", peer.uid));
        }
        if !caller.proxy.contains_key("github-user") {
            return Response::refusal(403, "this caller has no github-user allowlist, so it may not open the owner's sign-in");
        }
        if self.signing.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() {
            return Response::refusal(409, "a sign-in is already open and its link went to the caller that opened it; wait for it to end, at most 15 minutes");
        }
        self.active.fetch_add(1, Ordering::SeqCst);
        let ending = Ending { signing: Arc::clone(&self.signing), active: Arc::clone(&self.active), born: self.born, last: Arc::clone(&self.last) };
        let (listener, login) = match crate::owner::open(&self.minter.source) {
            Ok(opened) => opened,
            Err(why) => return Response::refusal(502, &why),
        };
        let url = login.url();
        let spawned = std::thread::Builder::new().spawn(move || {
            let _ending = ending;
            match login.serve(&listener) {
                Ok(()) => eprintln!("north-broker: owner login stored the owner's sign-in"),
                Err(why) => eprintln!("north-broker: owner login ended: {why}"),
            }
            drop(listener);
        });
        if spawned.is_err() {
            return Response::refusal(503, "the broker has no thread to serve the sign-in with");
        }
        Response::json(200, &json!({ "url": url }))
    }

    fn github_child(&self, peer: &Peer, caller: &Caller, body: &Value, now: i64) -> (Response, String) {
        let what = format!("github child {:?}#{}", body["repository"].as_str().unwrap_or_default(), body["parent"]);
        let granted = (|| -> Result<Value, (u16, String)> {
            if let Some(field) = ["repository_id", "parent_id"].into_iter().find(|field| body.get(field).is_some()) {
                return Err((403, format!("a child names its repository and parent number; the broker resolves {field} itself")));
            }
            let child = Child::from_json(body).ok_or((400, "a child needs repository, parent, issue_type_id, label_ids, title and body".to_owned()))?;
            let ceiling = caller.github.get("agent").ok_or_else(|| (403, format!("uid {} may not create issues", peer.uid)))?;
            let permissions = Permissions::from([("issues".to_owned(), "write".to_owned())]);
            let scope = ceiling.scope("agent", std::slice::from_ref(&child.repository), &permissions).map_err(|why| (403, why))?;
            let application = app("agent").ok_or((500, "no agent app".to_owned()))?;
            self.minter.create_child(application, &scope, ceiling, &child, now)
        })();
        match granted {
            Ok(issue) => (Response::json(200, &issue), what),
            Err((status, why)) => (Response::refusal(status, &why), what),
        }
    }

    fn reuse(&self, key: &str, now: i64, valid_for: i64) -> Option<Minted> {
        if self.minter.holds_installation_token() {
            return None;
        }
        let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let minted = &state.held.get(&digest(state.reused.get(key)?))?.minted;
        (Timestamp::parse_rfc3339(&minted.expires_at)?.unix_seconds() - now > REUSE_MARGIN.max(valid_for)).then(|| minted.clone())
    }

    fn remember(&self, key: &str, uid: u32, app_name: &str, minted: &Minted, now: i64) {
        let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        state.held.retain(|_, held| Timestamp::parse_rfc3339(&held.minted.expires_at).is_some_and(|expires| expires.unix_seconds() > now));
        let State { held, reused } = &mut *state;
        reused.retain(|_, token| held.contains_key(&digest(token)));
        state.held.insert(digest(&minted.token), Held { uid, app: app_name.to_owned(), minted: minted.clone() });
        state.reused.insert(key.to_owned(), minted.token.clone());
    }

    fn inspect(&self, peer: &Peer, body: &Value) -> Response {
        let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match body["token"].as_str().and_then(|token| state.held.get(&digest(token))).filter(|held| held.uid == peer.uid) {
            Some(held) => {
                let mut answer = grant_json(&held.minted, false);
                answer["app"] = json!(held.app);
                Response::json(200, &answer)
            }
            None => Response::refusal(403, "the broker granted no such token to this uid"),
        }
    }

    fn proxy(&self, caller: &Caller, request: &Request, target: &str) -> (Response, String) {
        let what = format!("{:?} {:?}", request.method, route(target));
        let Some((name, path, query)) = split(target) else { return (Response::refusal(404, "no such route"), what) };
        let Some(provider) = self.providers.iter().find(|provider| provider.name == name) else { return (Response::refusal(404, &format!("no provider {name}")), what) };
        let rules = match caller.proxy.get(name).map(|rules| Rules::new(rules)) {
            Some(Ok(rules)) => rules,
            Some(Err(why)) => return (Response::refusal(500, &why), what),
            None => return (Response::refusal(403, &format!("this caller has no {name} allowlist; {} /{path} is refused", request.method)), what),
        };
        (provider.forward(&self.minter.source, &rules, request, path, query), what)
    }
}

struct Deadline<'a> {
    stream: &'a UnixStream,
    until: Instant,
}

impl Read for Deadline<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self.until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(remaining))?;
        (&*self.stream).read(buffer)
    }
}

fn since(born: Instant) -> u64 {
    u64::try_from(born.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn grant_json(minted: &Minted, with_token: bool) -> Value {
    let mut answer = json!({ "expires_at": minted.expires_at, "repositories": minted.repositories, "permissions": minted.permissions });
    if with_token {
        answer["token"] = json!(minted.token);
    }
    answer
}

fn digest(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn route(target: &str) -> String {
    target.split('?').next().unwrap_or_default().to_owned()
}

fn error_of(response: &Response) -> String {
    serde_json::from_slice::<Value>(&response.body).ok().and_then(|body| body["error"].as_str().map(str::to_owned)).unwrap_or_else(|| format!("HTTP {}", response.status))
}

pub(crate) fn peer(stream: &UnixStream) -> Option<Peer> {
    let held = socket_peer::hold(stream, |pid| (std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok(), std::fs::read_to_string(format!("/proc/{pid}/status")).ok()))?;
    let (cgroup, status) = held.read;
    Some(Peer { uid: held.uid, pid: held.pid, lane_only: cgroup.as_deref().is_none_or(session_scope::lane_only_cgroup), no_new_privs: status.as_deref().is_none_or(no_new_privileges), unit: cgroup.as_deref().map_or_else(|| "-".to_owned(), unit_of) })
}

fn no_new_privileges(status: &str) -> bool {
    !status.lines().find_map(|line| line.strip_prefix("NoNewPrivs:")).is_some_and(|value| value.trim() == "0")
}

fn unit_of(cgroup: &str) -> String {
    cgroup.lines().filter_map(|line| line.rsplit('/').next()).find(|leaf| leaf.ends_with(".service") || leaf.ends_with(".scope")).unwrap_or("-").to_owned()
}

fn log(peer: &Peer, what: &str, extra: &str, verdict: &str) {
    eprintln!("north-broker: uid={} pid={} unit={} {what}{extra} -> {verdict}", peer.uid, peer.pid, peer.unit);
}
