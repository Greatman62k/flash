//! `flash limit`: show, set or remove this project's vault size limit.
//!
//! The limit is the `MAX_BYTES` file in the vault directory (see
//! `flash_engine::vault::quota`); this command writes it so nobody has to by
//! hand. Making Flash stricter (a first limit, or a lower one) needs no
//! confirmation. Raising or removing a limit, or replacing one that cannot be
//! read, lifts a block, so it is asked of a person at a terminal like
//! `flash allow-once`, and is written to the event log first. An agent may not
//! set any limit: a small one blocks every guarded command.

use anyhow::{Context, Result, bail};
use flash_engine::Vault;
use flash_engine::vault::quota;

use crate::output::{Tone, Ui};
use crate::{confirm, events, project, trust};

const KIB: u64 = 1024;

pub fn run(size: Option<&str>, remove: bool) -> u8 {
    match run_limit(size, remove) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error:#}");
            1
        }
    }
}

fn run_limit(size: Option<&str>, remove: bool) -> Result<()> {
    // A size that cannot be read is an error before anything is looked at.
    let wanted = size
        .map(parse_size)
        .transpose()
        .map_err(anyhow::Error::msg)?;
    let current = std::env::current_dir().context("read current directory")?;
    let home = trust::cli_home()?;
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault_root = project::vault_path(&home, &workspace)?;
    let vault = Vault::open(&vault_root).with_context(|| {
        format!(
            "project {} is not protected; run `flash on` there",
            workspace.display()
        )
    })?;
    let mut ui = Ui::detect();
    match (wanted, remove) {
        (None, false) => show(&vault, &mut ui),
        (Some(bytes), false) => set(&vault, &home, &workspace, bytes, &mut ui),
        (None, true) => remove_it(&vault, &home, &workspace, &mut ui),
        (Some(_), true) => bail!("give a size or --remove, not both"),
    }
}

fn show(vault: &Vault, ui: &mut Ui) -> Result<()> {
    match quota::limit(vault)? {
        Some(bytes) if bytes < KIB => ui.styled_line(
            Tone::Ok,
            format_args!("flash: size limit {}", describe(bytes)),
        )?,
        Some(bytes) => ui.styled_line(
            Tone::Ok,
            format_args!("flash: size limit {} ({bytes} bytes)", describe(bytes)),
        )?,
        None => ui.styled_line(
            Tone::Muted,
            format_args!("flash: no size limit on this project's vault"),
        )?,
    };
    Ok(())
}

fn set(
    vault: &Vault,
    home: &std::path::Path,
    workspace: &std::path::Path,
    bytes: u64,
    ui: &mut Ui,
) -> Result<()> {
    // Unreadable counts as a block that setting a limit would lift.
    let existing = quota::limit(vault);
    if let Ok(Some(old)) = existing
        && old == bytes
    {
        ui.styled_line(
            Tone::Muted,
            format_args!("flash: the size limit is already {}", describe(bytes)),
        )?;
        return Ok(());
    }
    // A small limit blocks every guarded command, so this is not an agent's call.
    confirm::refuse_an_agent().context("`flash limit`")?;
    let lifts_a_block = match existing {
        Ok(None) => false,
        Ok(Some(old)) => bytes > old,
        Err(_) => true,
    };
    let detail = match existing {
        Ok(Some(old)) => format!("set to {bytes} bytes, was {old}"),
        Ok(None) => format!("set to {bytes} bytes, was none"),
        Err(_) => format!("set to {bytes} bytes, replacing a limit that could not be read"),
    };
    if lifts_a_block {
        let prompt = format!(
            "Raise the vault size limit for {} to {}? [y/N] ",
            workspace.display(),
            describe(bytes)
        );
        if !approved(&prompt, home, workspace, &detail)? {
            return unchanged(ui);
        }
    }
    quota::set_limit(vault, bytes)?;
    if !lifts_a_block {
        events::record_best_effort(home, "limit", Some(workspace), &detail);
    }
    ui.styled_line(
        Tone::Ok,
        format_args!("flash: size limit set to {}", describe(bytes)),
    )?;
    Ok(())
}

fn remove_it(
    vault: &Vault,
    home: &std::path::Path,
    workspace: &std::path::Path,
    ui: &mut Ui,
) -> Result<()> {
    let existing = quota::limit(vault);
    if matches!(existing, Ok(None)) {
        ui.styled_line(
            Tone::Muted,
            format_args!("flash: no size limit on this project's vault"),
        )?;
        return Ok(());
    }
    let prompt = format!(
        "Remove the vault size limit for {}? [y/N] ",
        workspace.display()
    );
    if !approved(&prompt, home, workspace, "removed")? {
        return unchanged(ui);
    }
    quota::remove_limit(vault)?;
    ui.styled_line(Tone::Ok, format_args!("flash: size limit removed"))?;
    Ok(())
}

/// Ask a person, and write the event first: a change that lifts a block is
/// refused if it cannot be recorded.
fn approved(
    prompt: &str,
    home: &std::path::Path,
    workspace: &std::path::Path,
    detail: &str,
) -> Result<bool> {
    if !confirm::ask_person(prompt).context("`flash limit`")? {
        return Ok(false);
    }
    events::record(home, "limit", Some(workspace), detail)
        .context("refusing to lift the limit without recording it")?;
    Ok(true)
}

fn unchanged(ui: &mut Ui) -> Result<()> {
    ui.styled_line(Tone::Muted, format_args!("flash: size limit unchanged"))?;
    Ok(())
}

/// A size for a person: the largest binary unit that fits, one decimal.
fn describe(bytes: u64) -> String {
    const UNITS: [(&str, u64); 4] = [
        ("TiB", KIB * KIB * KIB * KIB),
        ("GiB", KIB * KIB * KIB),
        ("MiB", KIB * KIB),
        ("KiB", KIB),
    ];
    for (name, size) in UNITS {
        if bytes >= size {
            return format!("{:.1} {name}", bytes as f64 / size as f64);
        }
    }
    match bytes {
        1 => "1 byte".to_string(),
        _ => format!("{bytes} bytes"),
    }
}

/// Bytes as one whole number, with an optional binary unit: `K`, `M`, `G` or
/// `T`, or `KiB`, `MiB`, `GiB` or `TiB`, in either case. All are powers of 1024
/// to match what `flash status` prints. Decimal units (`GB`) are refused rather
/// than guessed, because a limit that is 7% off from what was meant is a quiet
/// way to be wrong.
pub(crate) fn parse_size(text: &str) -> std::result::Result<u64, String> {
    let text = text.trim();
    let digits_end = text
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(text.len());
    let (digits, unit) = text.split_at(digits_end);
    if digits.is_empty() {
        return Err(format!(
            "\"{text}\" is not a size; give a whole number of bytes, or a number with KiB, MiB, GiB or TiB"
        ));
    }
    let multiplier = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kib" => KIB,
        "m" | "mib" => KIB * KIB,
        "g" | "gib" => KIB * KIB * KIB,
        "t" | "tib" => KIB * KIB * KIB * KIB,
        "kb" | "mb" | "gb" | "tb" => {
            return Err(format!(
                "\"{text}\": sizes here are powers of 1024, so write {} instead, or give a number of bytes",
                binary_spelling(unit)
            ));
        }
        _ => {
            return Err(format!(
                "\"{text}\" is not a size; give a whole number of bytes, or a number with KiB, MiB, GiB or TiB"
            ));
        }
    };
    let number: u64 = digits
        .parse()
        .map_err(|_| format!("\"{text}\" is too large"))?;
    let bytes = number
        .checked_mul(multiplier)
        .ok_or_else(|| format!("\"{text}\" is too large"))?;
    if bytes == 0 {
        return Err("the limit must be greater than zero; use --remove to have none".to_string());
    }
    Ok(bytes)
}

fn binary_spelling(unit: &str) -> &'static str {
    match unit.trim().to_ascii_lowercase().as_str() {
        "kb" => "KiB",
        "mb" => "MiB",
        "gb" => "GiB",
        _ => "TiB",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_and_binary_units_parse() {
        assert_eq!(parse_size("1"), Ok(1));
        assert_eq!(parse_size("4096"), Ok(4096));
        assert_eq!(parse_size("4096B"), Ok(4096));
        assert_eq!(parse_size("2k"), Ok(2048));
        assert_eq!(parse_size("2KiB"), Ok(2048));
        assert_eq!(parse_size("3M"), Ok(3 * 1024 * 1024));
        assert_eq!(parse_size("5 GiB"), Ok(5 * 1024 * 1024 * 1024));
        assert_eq!(parse_size(" 5gib "), Ok(5 * 1024 * 1024 * 1024));
        assert_eq!(parse_size("1TiB"), Ok(1024 * 1024 * 1024 * 1024));
    }

    #[test]
    fn decimal_units_are_explained() {
        let message = parse_size("10GB").expect_err("decimal");
        assert!(
            message.contains("10GB") && message.contains("GiB"),
            "{message}"
        );
    }

    #[test]
    fn unclear_sizes_are_refused() {
        for text in [
            "",
            "G",
            "abc",
            "-1",
            "1.5G",
            "1 2",
            "5 parsecs",
            "0",
            "0GiB",
        ] {
            assert!(parse_size(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn sizes_that_overflow_are_refused() {
        assert!(parse_size("18446744073709551615").is_ok());
        assert!(parse_size("18446744073709551616").is_err());
        assert!(parse_size("18446744073709551615KiB").is_err());
        assert!(parse_size("99999999999999999999TiB").is_err());
    }

    #[test]
    fn sizes_are_described_in_the_largest_unit_that_fits() {
        assert_eq!(describe(1), "1 byte");
        assert_eq!(describe(500), "500 bytes");
        assert_eq!(describe(1536), "1.5 KiB");
        assert_eq!(describe(5 * 1024 * 1024 * 1024), "5.0 GiB");
        assert_eq!(describe(3 * 1024 * 1024 * 1024 * 1024), "3.0 TiB");
    }
}
