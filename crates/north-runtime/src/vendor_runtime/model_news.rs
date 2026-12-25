use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use regex::bytes::{Captures, Regex};

type Model = (String, u32, u32);

fn models(text: &[u8]) -> BTreeMap<Model, String> {
    let Ok(pattern) = Regex::new(r"claude-(opus|sonnet|haiku|fable)-([0-9]+)(?:-([0-9]{1,2}))?\b") else { return BTreeMap::new() };
    let field = |found: &Captures, index| found.get(index).map(|part| String::from_utf8_lossy(part.as_bytes()).into_owned()).unwrap_or_default();
    pattern.captures_iter(text).filter_map(|found| Some(((field(&found, 1), field(&found, 2).parse().ok()?, field(&found, 3).parse().unwrap_or(0)), field(&found, 0)))).collect()
}

pub(super) fn unnamed(previous: &[u8], promoted: &[u8], named: &[u8]) -> Vec<String> {
    let (before, known) = (models(previous), models(named));
    let superseded = |model: &Model| known.keys().any(|named| named.0 == model.0 && named >= model);
    models(promoted).into_iter().filter(|(model, _)| !before.contains_key(model) && !superseded(model)).map(|(_, name)| name).collect()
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
