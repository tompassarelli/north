use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use regex::bytes::Regex;

fn models(text: &[u8]) -> BTreeSet<String> {
    let Ok(pattern) = Regex::new(r"claude-(?:opus|sonnet|haiku|fable)-[0-9]+(?:-[0-9]{1,2})?\b") else { return BTreeSet::new() };
    pattern.find_iter(text).map(|found| String::from_utf8_lossy(found.as_bytes()).into_owned()).collect()
}

pub(super) fn unnamed(previous: &[u8], promoted: &[u8], named: &[u8]) -> Vec<String> {
    let (before, known) = (models(previous), models(named));
    models(promoted).into_iter().filter(|model| !before.contains(model) && !known.contains(model)).collect()
}

pub(super) fn announce(previous: Option<&Path>, promoted: &Path) {
    if previous.is_none_or(|previous| std::fs::canonicalize(promoted).is_ok_and(|now| now == previous)) {
        return;
    }
    let Some(previous) = previous.and_then(|path| std::fs::read(path).ok()) else { return };
    let Ok(promoted) = std::fs::read(promoted) else { return };
    let orchestration = north_base::platform::orchestration::path();
    let mut named = north_base::platform::harness::table(north_base::platform::harness::MODEL_CATALOG).as_bytes().to_vec();
    named.extend(std::fs::read(&orchestration).unwrap_or_default());
    let fresh = unnamed(&previous, &promoted, &named);
    if fresh.is_empty() {
        return;
    }
    let body = format!("This Claude Code release brings {}, which north's model catalog and the south pins in {} do not name yet.", fresh.join(", "), orchestration.display());
    println!("claude-runtime-update: new model: {body}");
    let _ = Command::new("notify-send").args(["--app-name=north runtime", "--urgency=critical", "Claude Code brings a new model", &body]).status();
}
