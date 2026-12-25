use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const SEND: &str = "mail:send";
const DELIVERED: &str = "mail:delivered";
const USAGE: &str = "usage: north ops mailbox --repo OWNER/NAME --session NAME [--resend-after SECS] [--notify-after SECS]";

struct Options {
    owner: String,
    name: String,
    session: String,
    resend_after: u64,
    notify_after: u64,
}

struct Mail {
    id: String,
    number: u64,
    title: String,
    stale_labels: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Sent {
    delivered: u64,
    resent: Option<u64>,
    notified: Option<u64>,
}

pub(crate) fn run(arguments: &[String]) -> u8 {
    let Some(options) = parse(arguments) else {
        eprintln!("{USAGE}");
        return 2;
    };
    match cycle(&options) {
        Ok(()) => 0,
        Err(reason) => {
            eprintln!("north ops mailbox: {reason}");
            1
        }
    }
}

fn parse(arguments: &[String]) -> Option<Options> {
    let mut values = BTreeMap::new();
    for pair in arguments.chunks(2) {
        let [flag, value] = pair else { return None };
        values.insert(flag.strip_prefix("--")?.to_owned(), value.clone());
    }
    let (owner, name) = values.get("repo")?.split_once('/')?;
    let seconds = |key: &str| values.get(key).map_or(Some(900), |value| value.parse().ok());
    Some(Options { owner: owner.to_owned(), name: name.to_owned(), session: values.get("session")?.clone(), resend_after: seconds("resend-after")?, notify_after: seconds("notify-after")? })
}

fn cycle(options: &Options) -> Result<(), String> {
    let repository = fetch(options)?;
    if repository["isPrivate"] != Value::Bool(true) {
        return Err(format!("{}/{} is not private, so no mail is delivered from it", options.owner, options.name));
    }
    let delivered_label = repository["delivered"]["id"].as_str().ok_or("the repository has no mail:delivered label")?.to_owned();
    let (waiting, delivered) = sort(&repository);
    let ledger_path = state_home().join(format!("north/mailbox/{}-{}.json", options.owner, options.name));
    let mut ledger: BTreeMap<u64, Sent> = std::fs::read(&ledger_path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    let now = unix_now();
    ledger.retain(|number, _| delivered.iter().any(|mail| mail.number == *number));
    for mail in &delivered {
        ledger.entry(mail.number).or_insert(Sent { delivered: now, ..Sent::default() });
    }
    let resend: Vec<&Mail> = delivered.iter().filter(|mail| ledger[&mail.number].resent.is_none() && now >= ledger[&mail.number].delivered + options.resend_after).collect();
    if !waiting.is_empty() || !resend.is_empty() {
        if !deliver(options, &waiting, &resend)? {
            return save(&ledger_path, &ledger);
        }
        relabel(&waiting, &delivered_label)?;
        for mail in &waiting {
            ledger.insert(mail.number, Sent { delivered: now, ..Sent::default() });
        }
        for mail in &resend {
            ledger.entry(mail.number).or_default().resent = Some(now);
        }
    }
    let unread: Vec<&Mail> = delivered.iter().filter(|mail| ledger[&mail.number].notified.is_none() && ledger[&mail.number].resent.is_some_and(|resent| now >= resent + options.notify_after)).collect();
    if !unread.is_empty() {
        notify(options, &unread)?;
        for mail in &unread {
            ledger.entry(mail.number).or_default().notified = Some(now);
        }
    }
    save(&ledger_path, &ledger)
}

fn fetch(options: &Options) -> Result<Value, String> {
    let query = "query($owner:String!,$name:String!){repository(owner:$owner,name:$name){isPrivate delivered:label(name:\"mail:delivered\"){id} issues(first:100,labels:[\"mail:send\",\"mail:delivered\"]){nodes{id number title labels(first:30){nodes{id name}}}}}}";
    let output = Command::new("gh")
        .args(["api", "graphql", "-f", &format!("query={query}"), "-f", &format!("owner={}", options.owner), "-f", &format!("name={}", options.name)])
        .output()
        .map_err(|error| format!("cannot run gh: {error}"))?;
    if !output.status.success() {
        return Err(format!("gh api graphql failed: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    let body: Value = serde_json::from_slice(&output.stdout).map_err(|error| format!("gh returned no JSON: {error}"))?;
    Ok(body["data"]["repository"].clone())
}

fn sort(repository: &Value) -> (Vec<Mail>, Vec<Mail>) {
    let mut waiting = Vec::new();
    let mut delivered = Vec::new();
    for issue in repository["issues"]["nodes"].as_array().into_iter().flatten() {
        let labels: Vec<(&str, &str)> = issue["labels"]["nodes"].as_array().into_iter().flatten().filter_map(|label| Some((label["id"].as_str()?, label["name"].as_str()?))).collect();
        let mail = Mail {
            id: issue["id"].as_str().unwrap_or_default().to_owned(),
            number: issue["number"].as_u64().unwrap_or_default(),
            title: issue["title"].as_str().unwrap_or_default().to_owned(),
            stale_labels: labels.iter().filter(|(_, name)| name.starts_with("mail:") && *name != DELIVERED).map(|(id, _)| (*id).to_owned()).collect(),
        };
        if labels.iter().any(|(_, name)| *name == SEND) {
            waiting.push(mail);
        } else {
            delivered.push(mail);
        }
    }
    (waiting, delivered)
}

fn deliver(options: &Options, waiting: &[Mail], resend: &[&Mail]) -> Result<bool, String> {
    let Some(socket) = session_socket(&options.session) else {
        println!("session {} is not open; {} issue(s) keep {SEND}", options.session, waiting.len());
        return Ok(false);
    };
    let mut names: Vec<String> = waiting.iter().map(|mail| format!("{} ({})", mail.number, mail.title)).collect();
    names.extend(resend.iter().map(|mail| format!("{} ({}, sent again: still {DELIVERED})", mail.number, mail.title)));
    let text = format!("Mail in {}: {}. Read each issue and its newest comments, set mail:read, then handle them.", options.name, names.join(", "));
    let line = json!({"type": "user", "message": {"role": "user", "content": text}}).to_string() + "\n";
    let refused = |error: std::io::Error| format!("the inbox of session {} at {} refused the message: {error}", options.session, socket.display());
    let mut stream = UnixStream::connect(&socket).map_err(refused)?;
    stream.write_all(line.as_bytes()).map_err(refused)?;
    stream.shutdown(std::net::Shutdown::Write).map_err(refused)?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).map_err(refused)?;
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    if reply.contains("\"error\"") {
        return Err(format!("the inbox of session {} answered {}", options.session, reply.trim()));
    }
    println!("delivered to {}: {text}", options.session);
    Ok(true)
}

fn session_socket(name: &str) -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let mut directories = vec![home.join(".claude/sessions")];
    directories.extend(std::fs::read_dir(home.join(".local/state/north/profiles")).into_iter().flatten().flatten().map(|entry| entry.path().join("sessions")));
    directories
        .iter()
        .flat_map(|directory| std::fs::read_dir(directory).into_iter().flatten().flatten())
        .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "json"))
        .filter_map(|entry| serde_json::from_slice::<Value>(&std::fs::read(entry.path()).ok()?).ok())
        .filter(|record| record["name"] == name && live(record))
        .max_by_key(|record| record["startedAt"].as_u64())
        .and_then(|record| Some(PathBuf::from(record["messagingSocketPath"].as_str()?)))
}

fn live(record: &Value) -> bool {
    let Some(pid) = record["pid"].as_u64() else { return false };
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { return false };
    let started = stat.rsplit_once(") ").and_then(|(_, rest)| rest.split_whitespace().nth(19));
    record["procStart"].as_str().is_none_or(|expected| started == Some(expected))
}

fn relabel(waiting: &[Mail], delivered_label: &str) -> Result<(), String> {
    if waiting.is_empty() {
        return Ok(());
    }
    let mut mutation = String::from("mutation{");
    for (index, mail) in waiting.iter().enumerate() {
        mutation.push_str(&format!("add{index}:addLabelsToLabelable(input:{{labelableId:{},labelIds:[{}]}}){{clientMutationId}}", json!(mail.id), json!(delivered_label)));
        if !mail.stale_labels.is_empty() {
            mutation.push_str(&format!("drop{index}:removeLabelsFromLabelable(input:{{labelableId:{},labelIds:{}}}){{clientMutationId}}", json!(mail.id), json!(mail.stale_labels)));
        }
    }
    mutation.push('}');
    let output = Command::new("gh").args(["api", "graphql", "-f", &format!("query={mutation}")]).output().map_err(|error| format!("cannot run gh: {error}"))?;
    if !output.status.success() {
        return Err(format!("delivered, but setting {DELIVERED} failed: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(())
}

fn notify(options: &Options, unread: &[&Mail]) -> Result<(), String> {
    let numbers: Vec<String> = unread.iter().map(|mail| format!("{} ({})", mail.number, mail.title)).collect();
    let body = format!("Session {} has not read: {}", options.session, numbers.join(", "));
    let status = Command::new("notify-send").args(["--app-name=north mailbox", &format!("Unread mail in {}", options.name), &body]).status().map_err(|error| format!("cannot run notify-send: {error}"))?;
    if !status.success() {
        return Err(format!("notify-send exited {status}"));
    }
    println!("notified: {body}");
    Ok(())
}

fn save(path: &Path, ledger: &BTreeMap<u64, Sent>) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("cannot write {}: {error}", path.display());
    std::fs::create_dir_all(path.parent().unwrap_or(path)).map_err(failed)?;
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(path)).map_err(failed)?;
    file.write_all(&serde_json::to_vec(ledger).unwrap_or_default()).map_err(failed)?;
    file.persist(path).map(drop).map_err(|error| failed(error.error))
}

fn state_home() -> PathBuf {
    north_base::platform::records_mirror::state_home()
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs())
}
