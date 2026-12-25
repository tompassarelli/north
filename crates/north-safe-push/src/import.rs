use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use north_foundation::foundation::step::{Refused, Step};
use north_lander::land::enqueue::confined_worker_here;
use north_lander::land::scans::outgoing::{denylist, email::commit_email_scan, sealed, secrets};

use crate::session::output_log::claim;
use crate::shell::Shell;
use crate::shell::git::{quiet, read};

const USAGE: &str = "usage: safe-push --import [--dry-run]\n\
publish a repository's existing branches to its private origin after the root push (safe-push --to main on an empty origin): every local branch origin lacks, after the secret scan, sealed secrets, the deny-list and commit email over the commits origin lacks, and none of the gates that judge new work against main, because these branches are the repository's history. It refuses a launched fleet session, a public origin, an origin URL that starts with '-', an origin without its default branch or whose default branch shares no history with the local one, an origin tag at a commit other than the local one, and an origin branch the local one does not contain.\n";
const BATCH: usize = 50;

pub fn run(arguments: &[String], shell: &Shell) -> u8 {
    let dry_run = match arguments {
        [] => false,
        [flag] if flag == "--dry-run" => true,
        [flag] if flag == "-h" || flag == "--help" => {
            print!("{USAGE}");
            return 0;
        }
        _ => {
            eprint!("safe-push: --import takes only --dry-run\n{USAGE}");
            return 2;
        }
    };
    match import(shell, dry_run, confined_worker_here()) {
        Ok(()) => 0,
        Err(Refused(code)) => code,
    }
}

pub(crate) fn import(shell: &Shell, dry_run: bool, confined: bool) -> Step {
    if confined {
        return Err(say("safe-push: --import runs only from the operator's or coordinator's session, never a launched fleet session; NOT pushed"));
    }
    let directory = shell.settings.working_directory.clone();
    let origin = shell.git.push_url().ok_or_else(|| say("safe-push: origin push URL unavailable"))?;
    if origin.starts_with('-') {
        return Err(say("safe-push: origin's push URL starts with '-'; NOT pushed"));
    }
    if shell.github.public(&origin) {
        return Err(say("safe-push: --import publishes only to a private origin; NOT pushed"));
    }
    let default = shell.git.default_branch();
    let remote = refs(&shell.origin.listing(&origin, &["refs/heads/*", "refs/tags/*"])?);
    let local = refs(&read(&directory, &["for-each-ref", "--format=%(objectname)\t%(refname)", "refs/heads", "refs/tags"])?);
    let default_ref = format!("refs/heads/{default}");
    let (Some(there), Some(here)) = (remote.get(&default_ref), local.get(&default_ref)) else {
        return Err(say(format!("safe-push: origin or this repository has no {default}; publish it first with safe-push --to {default}; NOT pushed")));
    };
    if !shell.git.is_ancestor(there, here) && !shell.git.is_ancestor(here, there) {
        return Err(say(format!("safe-push: origin's {default} at {there} shares no history with the local {default} at {here}; --import publishes only after this repository's own root push; NOT pushed")));
    }
    let differing = differing(&remote, &local, &default_ref, |there, here| shell.git.is_ancestor(there, here));
    if !differing.is_empty() {
        return Err(say(format!("safe-push: --import publishes only to an origin whose refs match this repository's; these differ: {}; NOT pushed", differing.join(", "))));
    }
    let outgoing = outgoing(&remote, &local, &default_ref);
    if outgoing.is_empty() {
        println!("safe-push: nothing to import: origin holds every local branch");
        return Ok(());
    }
    if !shell.processes.on_path("betterleaks") {
        return Err(say("safe-push: betterleaks not on PATH — refusing to import without a secret scan; NOT pushed"));
    }
    let known: BTreeSet<&str> = remote.values().map(String::as_str).filter(|oid| shell.git.has_commit(oid)).collect();
    scans(&directory, &outgoing, &known.into_iter().collect::<Vec<_>>(), there)?;
    if dry_run {
        println!("safe-push: ✓ clean (--dry-run) — would import {} branch(es) to origin", outgoing.len());
        return Ok(());
    }
    let claims = claim(shell)?;
    for (index, batch) in outgoing.chunks(BATCH).enumerate() {
        push(&directory, &origin, &claims.list, batch).inspect_err(|_| {
            if index > 0 {
                eprintln!("safe-push: {} branch(es) of earlier batches are on origin; run --import again for the rest", index * BATCH);
            }
        })?;
    }
    let landed = refs(&shell.origin.listing(&origin, &["refs/heads/*"])?);
    let missing: Vec<&str> = outgoing.iter().filter(|(name, oid)| landed.get(name) != Some(oid)).map(|(name, _)| name.as_str()).collect();
    if !missing.is_empty() {
        return Err(say(format!("safe-push: NOT imported: origin does not hold {}", missing.join(", "))));
    }
    println!("safe-push: imported {} branch(es) to origin", outgoing.len());
    Ok(())
}

fn refs(listing: &str) -> BTreeMap<String, String> {
    listing
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(_, name)| !name.ends_with("^{}"))
        .map(|(oid, name)| (name.to_owned(), oid.to_owned()))
        .collect()
}

pub fn differing(remote: &BTreeMap<String, String>, local: &BTreeMap<String, String>, default_ref: &str, behind: impl Fn(&str, &str) -> bool) -> Vec<String> {
    remote
        .iter()
        .filter(|(name, oid)| name.as_str() != default_ref && local.get(*name).is_none_or(|here| here != *oid && !(name.starts_with("refs/heads/") && behind(oid, here))))
        .map(|(name, _)| name.clone())
        .collect()
}

pub fn outgoing(remote: &BTreeMap<String, String>, local: &BTreeMap<String, String>, default_ref: &str) -> Vec<(String, String)> {
    local
        .iter()
        .filter(|(name, _)| name.starts_with("refs/heads/") && name.as_str() != default_ref && !remote.contains_key(*name))
        .map(|(name, oid)| (name.clone(), oid.clone()))
        .collect()
}

fn scans(directory: &Path, outgoing: &[(String, String)], known: &[&str], default_tip: &str) -> Step {
    let heads: BTreeSet<&str> = outgoing.iter().map(|(_, oid)| oid.as_str()).collect();
    let mut revisions: Vec<&str> = heads.into_iter().collect();
    revisions.push("--not");
    revisions.extend(known);
    let new = read(directory, &[&["rev-list", "--count"][..], &revisions].concat())?;
    if new == "0" {
        return Ok(());
    }
    println!("safe-push: scanning the {new} commit(s) origin lacks for secrets with betterleaks…");
    if secrets(directory, &revisions.join(" ")).is_err() {
        return Err(say("safe-push: ✗ SECRET DETECTED — fix the leak; NOT pushed."));
    }
    let owned: Vec<String> = revisions.iter().map(|revision| (*revision).to_owned()).collect();
    if commit_email_scan(directory, &owned).is_err() {
        return Err(say("safe-push: ✗ commit email refused; NOT pushed."));
    }
    let mut refused = Vec::new();
    for (name, head) in outgoing {
        let branch = name.strip_prefix("refs/heads/").unwrap_or(name);
        let only_new = [&["rev-list", "--count", head.as_str(), "--not"][..], known].concat();
        if read(directory, &only_new)? == "0" {
            continue;
        }
        let base = quiet(directory, &["merge-base", head, default_tip]).unwrap_or_default();
        let range = if base.is_empty() { head.clone() } else { format!("{base}..{head}") };
        if sealed(directory, &range).is_err() || denylist(directory, &base, head, branch).is_err() {
            refused.push(branch);
        }
    }
    if refused.is_empty() { Ok(()) } else { Err(say(format!("safe-push: ✗ sealed secrets or the deny-list refused {}; NOT pushed.", refused.join(", ")))) }
}

fn push(directory: &Path, origin: &str, claimed: &str, batch: &[(String, String)]) -> Step {
    let mut command = Command::new("git");
    command.current_dir(directory).env("SAFE_PUSH_ACTIVE", "1").env("SAFE_PUSH_OUTPUT_CLAIMED", claimed).args(["push", "--atomic", "--no-follow-tags", "--no-verify"]);
    command.args(batch.iter().map(|(name, _)| format!("--force-with-lease={name}:")));
    command.arg("--").arg(origin).args(batch.iter().map(|(name, oid)| format!("{oid}:{name}")));
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        _ => Err(say("safe-push: git push refused the import batch; NOT pushed")),
    }
}

fn say(message: impl std::fmt::Display) -> Refused {
    eprintln!("{message}");
    Refused(1)
}

#[cfg(test)]
#[path = "import_tests.rs"]
mod tests;
