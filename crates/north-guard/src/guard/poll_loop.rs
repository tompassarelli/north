use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::poll_loop_bounded;
use super::poll_loop_measured::{self, MeasuredDuration};
use crate::hook_input::{HookInput, Verdict};
use north_base::shell;

const LIMIT_SECONDS: f64 = 60.0;
const PREFIXES: &[&str] = &["exec", "command", "env", "nohup", "setsid", "nice", "ionice", "stdbuf", "time"];
const KEYWORDS: &[&str] = &["do", "then", "else", "{", "(", "!"];

static TASK_OUTPUT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/tmp/claude-[^\s'\x22;|&)]*/tasks/[^\s'\x22;|&)]*\.output").unwrap());
static LOOP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[\s;&|('\x22])(?:until|while|for)\s").unwrap());
static SLEEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[\s;&|('\x22])(?:sleep\s|read\s(?:[^;&|]*\s)?-[a-zA-Z]*t)").unwrap());
static ENDLESS_TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[\s;&|('\x22])tail\s[^;&|]*/dev/(?:zero|u?random|full)\b").unwrap());

pub(super) fn tails_endless_device(command: &str) -> bool {
    ENDLESS_TAIL.is_match(&shell::strip_heredocs(command))
}

const ENDLESS_TAIL_REFUSAL: &str = "No. `tail` on /dev/zero, /dev/random, /dev/urandom or /dev/full never reaches end of file and buffers what it reads without bound; four such tails exhausted memory and took down a whole session on 2026-12-25. \
     To wait, use run_in_background, Monitor, or `sleep` bounded at 60 s.";

pub(super) fn polls_task_output(command: &str) -> bool {
    let text = shell::strip_heredocs(command);
    TASK_OUTPUT.is_match(&text) && LOOP.is_match(&text) && SLEEP.is_match(&text)
}

const TASK_OUTPUT_REFUSAL: &str = "No. This call waits in a sleep or poll loop on a background task's output file, and the harness already wakes you when that task ends. \
     End your turn and let its completion notification arrive; to watch a log meanwhile, use Monitor with an until-loop.";

pub fn verdict(input: &HookInput) -> Verdict {
    if input.command().is_some_and(tails_endless_device) {
        return Verdict::Deny(ENDLESS_TAIL_REFUSAL.to_owned());
    }
    if input.runs_in_background() {
        return Verdict::Allow;
    }
    let Some(command) = input.command() else {
        return Verdict::Allow;
    };
    if polls_task_output(command) {
        return Verdict::Deny(TASK_OUTPUT_REFUSAL.to_owned());
    }
    let bound = ["timeout", "timeout_ms"]
        .iter()
        .find_map(|field| input.tool_input[*field].as_f64())
        .map_or(f64::INFINITY, |ms| ms / 1000.0);
    decide_with(command, bound, &poll_loop_measured::database()).map_or(Verdict::Allow, Verdict::Deny)
}

pub(super) fn decide_with(command: &str, bound: f64, capacity: &Path) -> Option<String> {
    let wait = waited(command, bound, 0);
    (wait > LIMIT_SECONDS).then(|| refusal(command, wait, poll_loop_measured::waited_on(command, capacity)))
}

fn advice(measured: Option<MeasuredDuration>) -> String {
    let Some(MeasuredDuration { shape, seconds, runs }) = measured else {
        return String::new();
    };
    let verdict = if seconds < LIMIT_SECONDS {
        "run it in the foreground and wait inline, with no sleep"
    } else {
        "run it with run_in_background and end your turn, so its exit wakes you"
    };
    format!("`{shape}` has a measured p75 of {seconds:.0} s over {runs} runs: {verdict}. ")
}

fn parses(source: &str) -> bool {
    std::process::Command::new("bash").args(["-n", "-c", source]).output().is_ok_and(|output| output.status.success())
}

fn refusal(command: &str, wait: f64, measured: Option<MeasuredDuration>) -> String {
    let measured = advice(measured);
    let span = if wait.is_finite() { format!("up to {wait:.0} s") } else { "until its condition holds".into() };
    let inline = poll_loop_bounded::command(command, LIMIT_SECONDS)
        .filter(|bounded| waited(bounded, f64::INFINITY, 0) <= LIMIT_SECONDS && parses(bounded))
        .map(|bounded| format!(" Run the wait as `{bounded}` and run it again while it times out."))
        .unwrap_or_default();
    format!(
        "{measured}No. This call waits {span} in a sleep or poll loop, and every wait over {LIMIT_SECONDS:.0} s holds a full-context request open. \
         For work that ends on its own, run it with run_in_background and end your turn: its exit notifies you. \
         To wake on a condition, use Monitor with an until-loop, or run the loop with run_in_background so its exit notifies you. \
         A sleep or a loop bounded by `timeout` at {LIMIT_SECONDS:.0} s or less runs inline.{inline}"
    )
}

#[derive(Default)]
struct Scan {
    loops: Vec<Loop>,
    groups: Vec<(f64, f64)>,
    closed: Option<(f64, f64)>,
    sleeping: f64,
    polling: f64,
}

struct Loop {
    polls: bool,
    sleeps: bool,
}

fn waited(source: &str, bound: f64, depth: usize) -> f64 {
    let Some(tokens) = shell::words(&shell::strip_heredocs(source)) else {
        return 0.0;
    };
    let mut scan = Scan::default();
    let mut segment: Vec<String> = Vec::new();
    let mut tokens = tokens.into_iter().peekable();
    while let Some(token) = tokens.next() {
        let redirect = token == "&"
            && (segment.last().is_some_and(|word| word.ends_with(['<', '>']))
                || tokens.peek().is_some_and(|word| word.starts_with('>')));
        if redirect || !shell::is_separator(&token) {
            segment.push(token);
            continue;
        }
        let operator = token.trim_matches('\n');
        let background = operator.ends_with('&') && !operator.ends_with("&&") && !operator.ends_with("|&");
        scan.segment(&std::mem::take(&mut segment), bound, depth, background);
        if token.contains('(') {
            scan.groups.push((scan.sleeping, scan.polling));
        }
        if token.contains(')') {
            scan.closed = scan.groups.pop();
        }
        match scan.closed {
            Some((sleeping, polling)) if background => (scan.sleeping, scan.polling, scan.closed) = (sleeping, polling, None),
            Some(_) if !token.contains(')') => scan.closed = None,
            _ => {}
        }
    }
    scan.segment(&segment, bound, depth, false);
    if scan.loops.iter().any(|lp| lp.polls && lp.sleeps) {
        scan.polling = scan.polling.max(bound);
    }
    scan.polling.max(scan.sleeping.min(bound))
}

impl Scan {
    fn segment(&mut self, segment: &[String], bound: f64, depth: usize, background: bool) {
        let start = segment.iter().take_while(|word| KEYWORDS.contains(&word.as_str())).count();
        let mut words = &segment[start..];
        match words.first().map(String::as_str) {
            Some(keyword @ ("while" | "until" | "for" | "select")) => {
                self.loops.push(Loop { polls: matches!(keyword, "while" | "until"), sleeps: false });
                if !matches!(keyword, "while" | "until") {
                    return;
                }
                words = &words[1..];
                while words.first().is_some_and(|word| word == "!") {
                    words = &words[1..];
                }
            }
            Some("done") => {
                if let Some(Loop { polls: true, sleeps: true }) = self.loops.pop()
                    && !background
                {
                    self.polling = self.polling.max(bound);
                }
                return;
            }
            _ => {}
        }
        let (words, limit) = bounded(words, bound);
        let wait = match words.first().map(|word| shell::basename(word)) {
            Some("sleep") => words[1..].iter().map_while(|word| seconds(word)).sum::<f64>().min(limit),
            Some("bash" | "sh") if depth < 8 => nested(words).map_or(0.0, |source| waited(&source, limit, depth + 1)),
            _ => 0.0,
        };
        if background || wait == 0.0 {
            return;
        }
        if self.loops.iter().any(|lp| lp.polls) {
            self.loops.iter_mut().for_each(|lp| lp.sleeps = true);
        } else {
            self.sleeping += wait;
        }
    }
}

fn bounded(segment: &[String], bound: f64) -> (&[String], f64) {
    let mut limit = bound;
    let mut index = 0;
    loop {
        index += shell::command(&segment[index..], PREFIXES);
        match segment.get(index).map(|word| shell::basename(word)) {
            Some("timeout") => {
                index += 1;
                while let Some(word) = segment.get(index).filter(|word| word.starts_with('-')) {
                    index += if matches!(word.as_str(), "-s" | "-k" | "--signal" | "--kill-after") { 2 } else { 1 };
                }
                if let Some(seconds) = segment.get(index).and_then(|word| seconds(word)) {
                    limit = limit.min(seconds);
                    index += 1;
                }
            }
            Some(word) if index > 0 && word.parse::<f64>().is_ok() => index += 1,
            _ => return (&segment[index..], limit),
        }
    }
}

fn nested(words: &[String]) -> Option<String> {
    let flag = words
        .iter()
        .skip(1)
        .position(|word| word.starts_with('-') && !word.starts_with("--") && word[1..].contains('c'))?
        + 1;
    words.get(flag + 1).cloned()
}

fn seconds(word: &str) -> Option<f64> {
    if word == "infinity" {
        return Some(f64::INFINITY);
    }
    let (number, unit) = match word.char_indices().last()? {
        (at, 's') => (&word[..at], 1.0),
        (at, 'm') => (&word[..at], 60.0),
        (at, 'h') => (&word[..at], 3600.0),
        (at, 'd') => (&word[..at], 86400.0),
        _ => (word, 1.0),
    };
    number.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0).map(|n| n * unit)
}
