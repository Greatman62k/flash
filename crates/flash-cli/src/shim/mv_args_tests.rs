use std::ffi::OsString;

use super::{LongMatch, MvArgs, OptionOrder, match_long, parse};

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

fn parsed(values: &[&str]) -> MvArgs {
    parse(&args(values), OptionOrder::Anywhere)
}

fn sources(parsed: &MvArgs) -> Vec<&str> {
    parsed
        .sources
        .iter()
        .map(|source| source.to_str().expect("utf-8 source"))
        .collect()
}

fn target(parsed: &MvArgs) -> Option<&str> {
    parsed
        .target_directory
        .as_ref()
        .map(|directory| directory.to_str().expect("utf-8 directory"))
}

/// `Ok(full name)` for an option, `Err(kind)` when it cannot be resolved.
fn resolve(name: &str) -> Result<&'static str, &'static str> {
    match match_long(name) {
        LongMatch::Option(option) => Ok(option.name),
        LongMatch::Ambiguous => Err("ambiguous"),
        LongMatch::Unknown => Err("unknown"),
    }
}

#[test]
fn long_options_resolve_by_exact_name_and_unambiguous_prefix() {
    let cases = [
        ("target-directory", "target-directory"),
        ("target-director", "target-directory"),
        ("target-dir", "target-directory"),
        ("target", "target-directory"),
        ("ta", "target-directory"),
        ("t", "target-directory"),
        ("no-target-directory", "no-target-directory"),
        ("no-target-dir", "no-target-directory"),
        ("no-t", "no-target-directory"),
        ("no-cl", "no-clobber"),
        ("no-co", "no-copy"),
        ("suffix", "suffix"),
        ("su", "suffix"),
        ("strip", "strip-trailing-slashes"),
        ("st", "strip-trailing-slashes"),
        ("update", "update"),
        ("u", "update"),
        ("backup", "backup"),
        ("b", "backup"),
        ("verb", "verbose"),
        ("vers", "version"),
        ("c", "context"),
        ("e", "exchange"),
        ("d", "debug"),
        ("f", "force"),
        ("i", "interactive"),
        ("h", "help"),
    ];
    for (typed, full) in cases {
        assert_eq!(resolve(typed), Ok(full), "--{typed}");
    }
}

#[test]
fn ambiguous_and_unknown_long_options_are_reported_separately() {
    for typed in ["s", "n", "no", "no-", "no-c", "v", "ve"] {
        assert_eq!(resolve(typed), Err("ambiguous"), "--{typed}");
    }
    for typed in [
        "",
        "bogus",
        "targets",
        "target-directoryx",
        "no-target-directoryx",
    ] {
        assert_eq!(resolve(typed), Err("unknown"), "--{typed}");
    }
}

#[test]
fn target_directory_is_found_in_every_long_spelling() {
    for spelling in [
        "--target-directory=D",
        "--target-dir=D",
        "--targ=D",
        "--t=D",
    ] {
        let result = parsed(&[spelling, "a"]);
        assert_eq!(target(&result), Some("D"), "{spelling}");
        assert_eq!(sources(&result), ["a"], "{spelling}");
        assert!(!result.unrecognized_option, "{spelling}");
    }
    for spelling in ["--target-directory", "--target-dir", "--targ", "--t"] {
        let result = parsed(&[spelling, "D", "a"]);
        assert_eq!(target(&result), Some("D"), "{spelling} D");
        assert_eq!(sources(&result), ["a"], "{spelling} D");
    }
}

#[test]
fn options_may_follow_operands() {
    let result = parsed(&["a", "b", "--targ=D"]);
    assert_eq!(target(&result), Some("D"));
    assert_eq!(sources(&result), ["a", "b"]);
}

#[test]
fn long_options_are_never_read_as_short_option_clusters() {
    // Each of these contains the letters `t`, `S` or `T` once read as a short
    // cluster. They are long options and must leave the operands untouched.
    let result = parsed(&[
        "--interactive",
        "--update",
        "--update=none",
        "--strip-trailing-slashes",
        "--verbose",
        "--force",
        "--no-clobber",
        "--no-copy",
        "--debug",
        "--exchange",
        "--backup",
        "--backup=numbered",
        "--context",
        "a",
        "b",
    ]);
    assert_eq!(target(&result), None);
    assert_eq!(sources(&result), ["a", "b"]);
    assert!(!result.no_target_directory);
    assert!(!result.unrecognized_option);
}

#[test]
fn suffix_consumes_its_value_in_every_spelling() {
    for command in [
        &["--suffix", "~", "a", "b"][..],
        &["--suffix=~", "a", "b"][..],
        &["--su", "~", "a", "b"][..],
        &["--su=~", "a", "b"][..],
        &["-S", "~", "a", "b"][..],
        &["-S~", "a", "b"][..],
        &["-vS", "~", "a", "b"][..],
        &["-vS~", "a", "b"][..],
        // `t~` is the suffix here, not a target-directory option.
        &["-vSt~", "a", "b"][..],
    ] {
        let result = parsed(command);
        assert_eq!(sources(&result), ["a", "b"], "{command:?}");
        assert_eq!(target(&result), None, "{command:?}");
        assert!(!result.unrecognized_option, "{command:?}");
    }
}

#[test]
fn no_target_directory_is_found_in_every_spelling() {
    for spelling in [
        "--no-target-directory",
        "--no-target-dir",
        "--no-t",
        "-T",
        "-vT",
    ] {
        let result = parsed(&[spelling, "a", "b"]);
        assert!(result.no_target_directory, "{spelling}");
        assert_eq!(sources(&result), ["a", "b"], "{spelling}");
    }
}

#[test]
fn short_target_directory_clusters() {
    for command in [
        &["-t", "D", "a"][..],
        &["-tD", "a"][..],
        &["-vt", "D", "a"][..],
        &["-vtD", "a"][..],
    ] {
        let result = parsed(command);
        assert_eq!(target(&result), Some("D"), "{command:?}");
        assert_eq!(sources(&result), ["a"], "{command:?}");
    }
}

#[test]
fn double_dash_ends_option_parsing() {
    let result = parsed(&["--", "--target-dir=D", "-t", "a"]);
    assert_eq!(target(&result), None);
    assert_eq!(sources(&result), ["--target-dir=D", "-t", "a"]);
    assert!(!result.unrecognized_option);
}

#[test]
fn a_lone_dash_is_an_operand() {
    let result = parsed(&["-", "a"]);
    assert_eq!(sources(&result), ["-", "a"]);
}

#[test]
fn unknown_ambiguous_and_malformed_options_are_flagged() {
    for command in [
        &["--bogus", "a", "b"][..],
        &["--bogus=1", "a", "b"][..],
        &["--s", "a", "b"][..],
        &["--no", "a", "b"][..],
        &["--ver", "a", "b"][..],
        &["--force=yes", "a", "b"][..],
        &["-Q", "a", "b"][..],
        &["-vQ", "a", "b"][..],
        &["-1", "a", "b"][..],
    ] {
        assert!(parsed(command).unrecognized_option, "{command:?}");
    }
}

#[test]
fn a_missing_option_value_leaves_the_target_unset() {
    for command in [&["a", "-t"][..], &["a", "--target-directory"][..]] {
        let result = parsed(command);
        assert_eq!(target(&result), None, "{command:?}");
        assert_eq!(sources(&result), ["a"], "{command:?}");
    }
}

fn parsed_posix(values: &[&str]) -> MvArgs {
    parse(&args(values), OptionOrder::UntilFirstOperand)
}

#[test]
fn posixly_correct_makes_everything_after_the_first_operand_a_source() {
    let parsed = parsed_posix(&["a", "-f", "--", "-t", "dir"]);

    assert_eq!(sources(&parsed), ["a", "-f", "--", "-t", "dir"]);
    assert_eq!(parsed.target_directory, None);
    assert!(!parsed.unrecognized_option);
}

#[test]
fn without_posixly_correct_the_same_arguments_are_options() {
    let parsed = parsed(&["a", "-f", "--", "-t", "dir"]);

    assert_eq!(sources(&parsed), ["a", "-t", "dir"]);
}

#[test]
fn posixly_correct_still_reads_options_before_the_first_operand() {
    let parsed = parsed_posix(&["-v", "--target-directory=dir", "a", "-T"]);

    assert_eq!(sources(&parsed), ["a", "-T"]);
    assert_eq!(parsed.target_directory, Some(OsString::from("dir")));
    assert!(!parsed.no_target_directory);
}

#[test]
fn posixly_correct_does_not_hide_an_unknown_option_before_the_first_operand() {
    let parsed = parsed_posix(&["--bogus", "a", "b"]);

    assert!(parsed.unrecognized_option);
}
