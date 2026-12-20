//! Option order under `POSIXLY_CORRECT`: the first operand ends the options.

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use super::{OptionOrder, mv_targets, rm_targets, targets_affect_workspace};

struct Layout {
    _temp: tempfile::TempDir,
    workspace: PathBuf,
    outside: PathBuf,
}

fn layout() -> Layout {
    let temp = tempfile::tempdir().expect("temp dir");
    // macOS `/var` is a symlink, so compare canonical paths.
    let root = fs::canonicalize(temp.path()).expect("canonical temp dir");
    let workspace = root.join("repo");
    let outside = root.join("outside");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::create_dir_all(&outside).expect("create outside");
    Layout {
        _temp: temp,
        workspace,
        outside,
    }
}

fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

/// Whether `rm` run in the workspace with these arguments reaches the workspace.
fn rm_reaches(layout: &Layout, values: &[&str], order: OptionOrder) -> bool {
    let targets = rm_targets(&layout.workspace, &args(values), order);
    targets_affect_workspace(&targets, &layout.workspace)
}

fn mv_reaches(layout: &Layout, values: &[&str], order: OptionOrder) -> bool {
    let targets = mv_targets(&layout.workspace, &args(values), order);
    targets_affect_workspace(&targets, &layout.workspace)
}

#[test]
fn rm_reads_an_option_after_an_operand_only_when_options_may_follow_operands() {
    let layout = layout();
    let elsewhere = layout.outside.join("x.txt");
    let elsewhere = elsewhere.to_str().expect("utf-8 path");
    let argv = [elsewhere, "-rf"];

    assert!(!rm_reaches(&layout, &argv, OptionOrder::Anywhere));
    assert!(rm_reaches(&layout, &argv, OptionOrder::UntilFirstOperand));
}

#[test]
fn rm_still_skips_options_before_the_first_operand_under_posixly_correct() {
    let layout = layout();
    let elsewhere = layout.outside.join("x.txt");
    let elsewhere = elsewhere.to_str().expect("utf-8 path");

    // `-f` and `-r` come first, so they are options and name nothing.
    let argv = ["-f", "-r", elsewhere];
    assert!(!rm_reaches(&layout, &argv, OptionOrder::UntilFirstOperand));
}

#[test]
fn rm_separator_after_an_operand_is_a_file_name_under_posixly_correct() {
    let layout = layout();
    let elsewhere = layout.outside.join("x.txt");
    let elsewhere = elsewhere.to_str().expect("utf-8 path");
    let argv = [elsewhere, "--"];

    assert!(!rm_reaches(&layout, &argv, OptionOrder::Anywhere));
    assert!(rm_reaches(&layout, &argv, OptionOrder::UntilFirstOperand));
}

#[test]
fn rm_separator_before_the_first_operand_behaves_the_same_in_both_orders() {
    let layout = layout();
    let elsewhere = layout.outside.join("x.txt");
    let elsewhere = elsewhere.to_str().expect("utf-8 path");
    let argv = ["--", elsewhere];

    assert!(!rm_reaches(&layout, &argv, OptionOrder::Anywhere));
    assert!(!rm_reaches(&layout, &argv, OptionOrder::UntilFirstOperand));
}

#[test]
fn mv_reads_a_flag_after_an_operand_as_a_source_under_posixly_correct() {
    let layout = layout();
    let source = layout.outside.join("a.txt");
    let directory = layout.outside.join("dir");
    fs::create_dir_all(&directory).expect("create directory");
    let argv = [
        source.to_str().expect("utf-8 path"),
        "-f",
        directory.to_str().expect("utf-8 path"),
    ];

    assert!(!mv_reaches(&layout, &argv, OptionOrder::Anywhere));
    assert!(mv_reaches(&layout, &argv, OptionOrder::UntilFirstOperand));
}

#[test]
fn mv_target_directory_value_does_not_end_the_options_under_posixly_correct() {
    let layout = layout();
    let directory = layout.outside.join("dir");
    let directory = directory.to_str().expect("utf-8 path");
    let source = layout.outside.join("a.txt");
    let source = source.to_str().expect("utf-8 path");

    // `dir` is the value of `-t`, not the first operand, so `-v` is still an
    // option and nothing here is inside the workspace.
    let argv = ["-t", directory, "-v", source];
    assert!(!mv_reaches(&layout, &argv, OptionOrder::UntilFirstOperand));

    // The first operand is `source`, so the `-f` after it is a source: a file
    // named `-f` in the working directory, which is the workspace.
    let argv = ["-t", directory, source, "-f"];
    assert!(mv_reaches(&layout, &argv, OptionOrder::UntilFirstOperand));
    assert!(!mv_reaches(&layout, &argv, OptionOrder::Anywhere));
}

#[test]
fn mv_target_directory_before_the_operands_is_read_in_both_orders() {
    let layout = layout();
    let inside = layout.workspace.join("nested");
    let inside = inside.to_str().expect("utf-8 path");
    let argv = ["-t", inside, "a.txt"];

    assert!(mv_reaches(&layout, &argv, OptionOrder::Anywhere));
    assert!(mv_reaches(&layout, &argv, OptionOrder::UntilFirstOperand));
}
