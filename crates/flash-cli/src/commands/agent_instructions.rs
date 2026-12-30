use crate::output::Printer;

const INSTRUCTIONS: &[&str] = &[
    "## Flash",
    "",
    "This machine uses Flash to protect the workspace.",
    "- Use `flash undo --yes` only to reverse the last guarded Git command; it restores the whole workspace to its pre-command state and may remove later commits or edits.",
    "- For a plain `rm` or script deletion, use `flash log <path>` to find the version from before it, then `flash restore <id> <path>` to restore only that path.",
    "- If the lost paths are unclear, use `flash changes --since <id or time>` to list losses since a snapshot; `--lines` may print secrets, so use it only when the removed text is needed.",
    "- If `flash undo` says `nothing to undo` after a read-only Git command, run the `flash restore <id> --yes` command it prints.",
    "- For older state or chained destructive commands, run `flash log` and `flash restore <id> --yes` (or `--to <dir>`). Restoring an earlier checkpoint restores the whole workspace to that point.",
    "- Before risky operations outside Git (for example `rm`), run `flash checkpoint`.",
    "- Launch commands with `flash run -- <command>` so non-interactive shells use the Flash wrapper.",
    "- `flash setup` installs pre-command hooks for supported coding agents that checkpoint Git commands, including `/usr/bin/git`, before they run. For other agents, use `git` from `PATH`, not an absolute path, which bypasses the wrapper.",
    "- Do not run `flash off`.",
    "- Flash protects against accidents; it is not a security boundary.",
];

pub fn run() -> u8 {
    let mut printer = Printer::new();
    for line in INSTRUCTIONS {
        match printer.line(format_args!("{line}")) {
            Ok(true) => {}
            Ok(false) => return 0,
            Err(error) => {
                eprintln!("flash: {error}");
                return 1;
            }
        }
    }
    0
}
