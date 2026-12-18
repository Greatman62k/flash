use crate::output::Printer;

const INSTRUCTIONS: &[&str] = &[
    "## Flash",
    "",
    "This machine uses Flash to protect the workspace.",
    "- If you delete or overwrite work by mistake, run `flash undo --yes`.",
    "- For older state, run `flash log` and `flash restore <id> --to <dir> --yes`.",
    "- Before risky operations outside Git (for example `rm`), run `flash checkpoint`.",
    "- Launch commands with `flash run -- <command>` so non-interactive shells use the Flash wrapper.",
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
