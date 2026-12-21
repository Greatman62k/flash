use crate::output::Printer;

const INSTRUCTIONS: &[&str] = &[
    "## Flash",
    "",
    "This machine uses Flash to protect the workspace.",
    "- If you delete or overwrite work by mistake, run `flash undo --yes`.",
    "- If `flash undo` says `nothing to undo` after a read-only Git command, run the `flash restore <id> --yes` command it prints.",
    "- For older state or chained destructive commands, run `flash log` and `flash restore <id> --yes` (or `--to <dir>`). Restoring an earlier checkpoint restores the whole workspace to that point.",
    "- Before risky operations outside Git (for example `rm`), run `flash checkpoint`.",
    "- Launch commands with `flash run -- <command>` so non-interactive shells use the Flash wrapper.",
    "- `flash setup` installs pre-command hooks for Claude Code, Codex CLI and OpenCode that checkpoint Git commands, including `/usr/bin/git`, before they run. For other agents, use `git` from `PATH`, not an absolute path, which bypasses the wrapper.",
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
