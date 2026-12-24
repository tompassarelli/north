use crate::hook_input::{HookInput, Verdict};

pub fn verdict(input: &HookInput) -> Verdict {
    if input.runs_in_background() {
        return Verdict::Allow;
    }
    match input.command() {
        Some(command) if super::poll_loop::polls_task_output(command) => Verdict::Deny(refusal()),
        _ => Verdict::Allow,
    }
}

fn refusal() -> String {
    "No. This call waits in a sleep or poll loop on a background task's output file, and the harness already wakes you when that task ends. \
     End your turn and let its completion notification arrive; to watch a log meanwhile, use Monitor with an until-loop."
        .to_owned()
}
