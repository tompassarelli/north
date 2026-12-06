use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use north_base::platform::process;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};

use crate::credentials::{GITHUB_USER_FILE, Source};
use crate::curl;

const EXCHANGE_LIMIT: Duration = Duration::from_secs(30);
const SOPS_LIMIT: Duration = Duration::from_secs(60);
const REFRESH_MARGIN: i64 = 300;
const LOGIN_PORT: u16 = 47661;
const LOGIN_WINDOW: Duration = Duration::from_secs(15 * 60);
const COOKIE: &str = "north_owner_login";
const LAPSED: &str = "the owner's GitHub sign-in has lapsed or was never made; ask the operator to open the link `north broker owner-login` prints and approve it on GitHub";
static REFRESH: Mutex<()> = Mutex::new(());

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs() as i64)
}

pub fn token(source: &Source) -> Result<String, String> {
    let _held = REFRESH.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut fields = source.present(GITHUB_USER_FILE)?.ok_or_else(|| LAPSED.to_owned())?;
    let now = now();
    if let Some(token) = due(&fields, now)? {
        return Ok(token);
    }
    let refresh = fields.get("refresh_token").cloned().unwrap_or_default();
    let answer = exchange(&fields, &[("grant_type", "refresh_token"), ("refresh_token", &refresh)])?;
    grant(&mut fields, &answer, now)?;
    store(source, &fields)?;
    fields.get("token").cloned().ok_or_else(|| LAPSED.to_owned())
}

fn due(fields: &BTreeMap<String, String>, now: i64) -> Result<Option<String>, String> {
    let token = fields.get("token").filter(|token| !token.is_empty()).cloned().ok_or_else(|| LAPSED.to_owned())?;
    let at = |name: &str| fields.get(name).and_then(|at| at.parse::<i64>().ok());
    if at("expires_at").is_none_or(|at| at > now + REFRESH_MARGIN) {
        return Ok(Some(token));
    }
    let refreshable = fields.get("refresh_token").is_some_and(|refresh| !refresh.is_empty()) && at("refresh_expires_at").is_none_or(|at| at > now);
    if refreshable { Ok(None) } else { Err(LAPSED.to_owned()) }
}

fn grant(fields: &mut BTreeMap<String, String>, answer: &Value, now: i64) -> Result<(), String> {
    let token = answer["access_token"].as_str().filter(|token| !token.is_empty()).ok_or_else(|| format!("GitHub refused the owner's sign-in: {}", answer["error"].as_str().unwrap_or("no token in the answer")))?;
    fields.insert("token".to_owned(), token.to_owned());
    let mut keep = |name: &str, value: Option<String>| match value {
        Some(value) => fields.insert(name.to_owned(), value),
        None => fields.remove(name),
    };
    keep("expires_at", answer["expires_in"].as_i64().map(|seconds| (now + seconds).to_string()));
    keep("refresh_token", answer["refresh_token"].as_str().filter(|refresh| !refresh.is_empty()).map(str::to_owned));
    keep("refresh_expires_at", answer["refresh_token_expires_in"].as_i64().map(|seconds| (now + seconds).to_string()));
    Ok(())
}

fn exchange(fields: &BTreeMap<String, String>, grant: &[(&str, &str)]) -> Result<Value, String> {
    let mut config = String::from("header = \"Accept: application/json\"\nuser-agent = \"north-broker\"\n");
    let client = [("client_id", fields.get("client_id").cloned().unwrap_or_default()), ("client_secret", fields.get("client_secret").cloned().unwrap_or_default())];
    for (name, value) in client.iter().map(|(name, value)| (*name, value.as_str())).chain(grant.iter().copied()) {
        config.push_str(&format!("data-urlencode = {}\n", curl::quoted(&format!("{name}={value}"))?));
    }
    let output = curl::run(&["--max-time", "25", "--proto", "=https", "--request", "POST", "https://github.com/login/oauth/access_token"], &config, EXCHANGE_LIMIT).ok_or("could not reach github.com to exchange the owner's sign-in")?;
    Ok(serde_json::from_slice(&output).unwrap_or(Value::Null))
}

fn store(source: &Source, fields: &BTreeMap<String, String>) -> Result<(), String> {
    let (Source::Sops { secrets, state }, Some(file)) = (source, source.written(GITHUB_USER_FILE)) else { return Err("only the user broker keeps the owner's sign-in".to_owned()) };
    let south = secrets.parent().ok_or("the secrets directory has no parent")?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(state).map_err(|error| format!("cannot create {}: {error}", state.display()))?;
    crate::credentials::owned(state, true)?;
    let mut command = Command::new("sops");
    command.arg("--config").arg(south.join(".sops.yaml")).args(["--encrypt", "--input-type", "json", "--output-type", "yaml", "--filename-override", &format!("secrets/{GITHUB_USER_FILE}"), "/dev/stdin"]);
    let output = match process::try_run_command_within(command, Some(json!(fields).to_string().as_bytes()), SOPS_LIMIT) {
        Ok(Some(output)) => output,
        Ok(None) => return Err(format!("sops did not encrypt the owner's sign-in within {} s", SOPS_LIMIT.as_secs())),
        Err(error) => return Err(format!("cannot run sops: {error}")),
    };
    if !output.status.success() || output.stdout.is_empty() {
        return Err("sops could not encrypt the owner's sign-in".to_owned());
    }
    let temporary = state.join(format!(".{GITHUB_USER_FILE}.{}", random_hex::<8>()?));
    let written = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary).and_then(|mut out| out.write_all(&output.stdout).and_then(|()| out.sync_all())).and_then(|()| std::fs::rename(&temporary, &file));
    written.map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        format!("cannot write {}: {error}", file.display())
    })
}

pub struct Login {
    source: Source,
    fields: BTreeMap<String, String>,
    base: String,
    start: String,
    state: String,
    name: String,
    cookie: String,
    started: bool,
    created: bool,
    installing: bool,
}

pub fn open(source: &Source) -> Result<(TcpListener, Login), String> {
    if source.written(GITHUB_USER_FILE).is_none() {
        return Err("owner-login runs in the user broker, which keeps south's secrets with sops".to_owned());
    }
    let fields = source.present(GITHUB_USER_FILE)?.unwrap_or_default();
    let listener = TcpListener::bind(("127.0.0.1", LOGIN_PORT)).map_err(|error| format!("cannot listen on 127.0.0.1:{LOGIN_PORT}: {error}"))?;
    Ok((listener, Login::new(source.clone(), fields, format!("http://127.0.0.1:{LOGIN_PORT}"))?))
}

struct Target {
    path: String,
    query: BTreeMap<String, String>,
    cookies: Vec<(String, String)>,
}

impl Login {
    fn new(source: Source, fields: BTreeMap<String, String>, base: String) -> Result<Self, String> {
        Ok(Self { source, fields, base, start: random_hex::<16>()?, state: random_hex::<16>()?, name: format!("{COOKIE}_{}", random_hex::<4>()?), cookie: random_hex::<16>()?, started: false, created: false, installing: false })
    }

    pub fn url(&self) -> String {
        format!("{}/{}", self.base, self.start)
    }

    pub fn serve(mut self, listener: &TcpListener) -> Result<(), String> {
        listener.set_nonblocking(true).map_err(|error| error.to_string())?;
        let until = Instant::now() + LOGIN_WINDOW;
        while Instant::now() < until {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            let Some(target) = stream.set_nonblocking(false).ok().and_then(|()| request_target(&mut stream)) else { continue };
            let (reply, done) = match self.answer(&target) {
                Ok(answer) => answer,
                Err(why) => {
                    let _ = stream.write_all(page(&escape(&why)).as_bytes());
                    return Err(why);
                }
            };
            let _ = stream.write_all(reply.as_bytes());
            if done {
                return Ok(());
            }
        }
        Err(format!("the owner did not finish signing in within {} minutes", LOGIN_WINDOW.as_secs() / 60))
    }

    fn answer(&mut self, target: &Target) -> Result<(String, bool), String> {
        if !self.started && target.path == format!("/{}", self.start) {
            self.started = true;
            return Ok((self.begin().replacen("\r\n", &format!("\r\nSet-Cookie: {}={}; HttpOnly; SameSite=Lax; Path=/\r\n", self.name, self.cookie), 1), false));
        }
        if !self.holds(target) {
            return Ok((status("403 Forbidden"), false));
        }
        let state = target.query.get("state").map(String::as_str);
        let code = target.query.get("code").map_or("", String::as_str);
        Ok(match target.path.as_str() {
            "/created" if state == Some(self.state.as_str()) && !self.created && !self.fields.contains_key("client_id") => {
                self.created = true;
                (self.created(code)?, false)
            }
            "/authorized" if state == Some(self.state.as_str()) || (state.is_none() && self.installing) => self.authorized(code)?,
            _ => (status("404 Not Found"), false),
        })
    }

    fn holds(&self, target: &Target) -> bool {
        target.cookies.iter().any(|(name, value)| *name == self.name && *value == self.cookie)
    }

    fn authorized(&mut self, code: &str) -> Result<(String, bool), String> {
        if let Err(why) = exchange(&self.fields, &[("code", code)]).and_then(|answer| grant(&mut self.fields, &answer, now())) {
            return Ok((page(&escape(&why)), false));
        }
        self.fields.insert("installed".to_owned(), "true".to_owned());
        let _held = REFRESH.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        store(&self.source, &self.fields)?;
        let signed = page("Signed in. North can now create private repositories for you; close this tab.");
        Ok((signed.replacen("\r\n", &format!("\r\nSet-Cookie: {}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0\r\n", self.name), 1), true))
    }

    fn begin(&mut self) -> String {
        let field = |name: &str| self.fields.get(name).filter(|value| !value.is_empty());
        match (field("client_id"), field("client_secret"), field("app_slug")) {
            (Some(client), Some(_), _) if field("installed").is_some() => redirect(&format!("https://github.com/login/oauth/authorize?client_id={}&redirect_uri={}&state={}", encode(client), encode(&format!("{}/authorized", self.base)), self.state)),
            (Some(_), Some(_), Some(slug)) => {
                let location = format!("https://github.com/apps/{}/installations/new?state={}", encode(slug), self.state);
                self.installing = true;
                redirect(&location)
            }
            (None, None, None) => page(&manifest_page(&self.base, &self.state)),
            _ => page(&escape(&format!("{GITHUB_USER_FILE} holds part of a GitHub App (it needs client_id, client_secret and app_slug); delete the App on GitHub and the file, then sign in again"))),
        }
    }

    fn created(&mut self, code: &str) -> Result<String, String> {
        let app = convert(code)?;
        self.fields.extend(app);
        let _held = REFRESH.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        store(&self.source, &self.fields)?;
        Ok(self.begin())
    }
}

fn random_hex<const N: usize>() -> Result<String, String> {
    let mut bytes = [0u8; N];
    SystemRandom::new().fill(&mut bytes).map_err(|_| "no randomness for the sign-in")?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn convert(code: &str) -> Result<BTreeMap<String, String>, String> {
    let url = format!("https://api.github.com/app-manifests/{}/conversions", encode(code));
    let config = "header = \"Accept: application/vnd.github+json\"\nuser-agent = \"north-broker\"\n";
    let output = curl::run(&["--max-time", "25", "--proto", "=https", "--request", "POST", &url], config, EXCHANGE_LIMIT).ok_or("could not reach api.github.com to finish creating the app")?;
    let answer: Value = serde_json::from_slice(&output).unwrap_or(Value::Null);
    let fields: BTreeMap<String, String> = [("client_id", "client_id"), ("client_secret", "client_secret"), ("app_slug", "slug")].iter().filter_map(|(key, field)| Some(((*key).to_owned(), answer[*field].as_str()?.to_owned()))).collect();
    if fields.len() == 3 { Ok(fields) } else { Err(format!("GitHub did not convert the app manifest: {}", answer["message"].as_str().unwrap_or("no client in the answer"))) }
}

fn manifest_page(base: &str, state: &str) -> String {
    let manifest = json!({
        "name": format!("north-repos-{}", random_hex::<3>().unwrap_or_default()),
        "url": "https://github.com",
        "hook_attributes": { "url": "https://github.com", "active": false },
        "redirect_url": format!("{base}/created"),
        "callback_urls": [format!("{base}/authorized")],
        "request_oauth_on_install": true,
        "public": false,
        "default_permissions": { "administration": "write" },
    });
    format!(
        "<!doctype html><title>north sign-in</title><form id=f method=post action=\"https://github.com/settings/apps/new?state={state}\"><input type=hidden name=manifest value=\"{}\"><button>Continue to GitHub</button></form><script>document.getElementById('f').submit()</script>",
        escape(&manifest.to_string())
    )
}

fn request_target(stream: &mut TcpStream) -> Option<Target> {
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let mut head = Vec::new();
    let mut buffer = [0u8; 2048];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") && head.len() < 16384 {
        let read = stream.read(&mut buffer).ok().filter(|read| *read > 0)?;
        head.extend_from_slice(&buffer[..read]);
    }
    let text = String::from_utf8_lossy(&head);
    let mut lines = text.lines();
    let target = lines.next()?.strip_prefix("GET ")?.split(' ').next()?.to_owned();
    let cookies = lines.filter_map(|line| line.split_once(':')).filter(|(name, _)| name.trim().eq_ignore_ascii_case("cookie")).flat_map(|(_, value)| value.split(';')).filter_map(|pair| pair.trim().split_once('=')).map(|(name, value)| (name.to_owned(), value.to_owned())).collect();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let decode = |text: &str| percent_decode_str(&text.replace('+', " ")).decode_utf8_lossy().into_owned();
    Some(Target { path: path.to_owned(), query: query.split('&').filter_map(|pair| pair.split_once('=')).map(|(key, value)| (decode(key), decode(value))).collect(), cookies })
}

fn encode(text: &str) -> String {
    utf8_percent_encode(text, NON_ALPHANUMERIC).to_string()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn redirect(location: &str) -> String {
    format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nCache-Control: no-store\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
}

fn status(line: &str) -> String {
    format!("HTTP/1.1 {line}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
}

fn page(body: &str) -> String {
    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

#[cfg(test)]
#[path = "owner_tests.rs"]
mod tests;
