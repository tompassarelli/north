use std::path::Path;
use std::process::Command;
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;

const DEADLINE: Duration = Duration::from_secs(300);
const PROMPT: &str = "Run exactly this bash command and nothing else: grep -r north-contract-probe .";
const HOOKS: [&str; 5] = ["SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse", "Stop"];
const GUARD_REWRITE: &str = "modern-search-guard: rewrote";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Success,
    #[serde(other)]
    Failed,
}

fn succeeded(field: &Value) -> bool {
    Outcome::deserialize(field).is_ok_and(|outcome| outcome == Outcome::Success)
}

fn newest_opus(catalog: &str) -> Option<String> {
    let pattern = Regex::new(r"claude-opus-([0-9]+)-([0-9]{1,2})\b").ok()?;
    pattern.captures_iter(catalog).filter_map(|found| Some(((found[1].parse::<u32>().ok()?, found[2].parse::<u32>().ok()?), found[0].to_owned()))).max().map(|(_, model)| model)
}

pub(super) fn passes(binary: &Path) -> bool {
    let violations = probe(binary).unwrap_or_else(|error| vec![error]);
    for violation in &violations {
        eprintln!("contract-probe: {violation}");
    }
    violations.is_empty()
}

fn probe(binary: &Path) -> Result<Vec<String>, String> {
    let model = newest_opus(north_base::platform::harness::table(north_base::platform::harness::MODEL_CATALOG)).ok_or("north's model catalog names no claude-opus model")?;
    let version = Command::new(binary).arg("--version").env("DISABLE_AUTOUPDATER", "1").output().map_err(|error| format!("cannot run {}: {error}", binary.display()))?;
    let version = String::from_utf8_lossy(&version.stdout).split_whitespace().next().unwrap_or_default().to_owned();
    let directory = tempfile::tempdir_in(north_base::profiles::home().join(".local/state/north")).map_err(|error| error.to_string())?;
    let launcher = north_base::profiles::home().join(".local/bin/claude");
    let mut command = Command::new(&launcher);
    command.args(["-p", "--output-format", "stream-json", "--verbose", "--include-hook-events", "--model", &model, PROMPT]).current_dir(directory.path()).env("CLAUDE_RUNTIME", binary).env("DISABLE_AUTOUPDATER", "1");
    for name in ["CLAUDE_CONFIG_DIR", "CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDECODE", "CLAUDE_CODE_SESSION_ID", "CLAUDE_CODE_CHILD_SESSION", "CLAUDE_CODE_ENTRYPOINT"] {
        command.env_remove(name);
    }
    let output = north_base::platform::process::run_command_within(command, None, DEADLINE).ok_or_else(|| format!("{} did not finish a guarded turn within {DEADLINE:?}", launcher.display()))?;
    let frames: Vec<Value> = String::from_utf8_lossy(&output.stdout).lines().filter(|line| !line.trim().is_empty()).map(|line| serde_json::from_str(line).map_err(|error| format!("unparsed stream line {line}: {error}"))).collect::<Result<_, _>>()?;
    println!("contract-probe: guarded turn on {model} with {version}, {} stream frames", frames.len());
    let mut violations = check(&frames, &model, &version);
    if !output.status.success() {
        violations.push(format!("the turn exited {}", output.status));
    }
    if violations.is_empty() {
        println!("contract-probe: ok (init names {model} and {version}; {} fired with responses; guard rewrite seen; result success)", HOOKS.join(", "));
    }
    Ok(violations)
}

fn check(frames: &[Value], model: &str, version: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let init = frames.iter().find(|frame| frame["type"] == "system" && frame["subtype"] == "init");
    if !init.is_some_and(|init| init["model"].as_str().is_some_and(|named| named.starts_with(model)) && init["claude_code_version"] == version) {
        violations.push(format!("the init frame does not name {model} and {version}: {:?}", init.map(|init| (&init["model"], &init["claude_code_version"]))));
    }
    check_hooks(frames, &mut violations);
    let result = frames.iter().rev().find(|frame| frame["type"] == "result");
    if !result.is_some_and(|result| succeeded(&result["subtype"]) && result["is_error"] == false) {
        violations.push(format!("the result is not success: {:?}", result.map(|result| (&result["subtype"], &result["terminal_reason"]))));
    }
    violations
}

fn check_hooks(frames: &[Value], violations: &mut Vec<String>) {
    let responses: Vec<&Value> = frames.iter().filter(|frame| frame["subtype"] == "hook_response").collect();
    for hook in HOOKS {
        if !responses.iter().any(|response| response["hook_event"] == hook && succeeded(&response["outcome"])) {
            violations.push(format!("no successful {hook} hook response"));
        }
    }
    if !responses.iter().any(|response| response["hook_event"] == "PreToolUse" && response["output"].as_str().is_some_and(|text| text.contains(GUARD_REWRITE))) {
        violations.push("no PreToolUse guard rewrote the recursive grep".into());
    }
}
