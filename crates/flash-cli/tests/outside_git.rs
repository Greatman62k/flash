//! Git writing outside the project: the file is copied before Git runs.

mod common;

use std::fs;

use common::{assert_success, machine, stderr, stdout};

#[test]
fn a_file_git_writes_outside_the_project_can_be_put_back() {
    let machine = machine();
    // Copies are only written once `flash setup` has run.
    fs::write(machine.home.join("env.sh"), "").expect("mark set up");
    let outside = machine.temp.path().join("out.txt");
    let prefix = machine.temp.path().join("outdir");
    fs::create_dir(&prefix).expect("make outdir");
    let output = format!("--output={}", outside.display());
    let path = outside.to_str().expect("utf-8");
    let into = format!("--prefix={}/", prefix.display());
    let cases: [(&[&str], _); 6] = [
        (&["diff", &output], outside.clone()),
        (&["log", "-1", "--output", path], outside.clone()),
        (&["archive", "-o", path, "HEAD"], outside.clone()),
        (&["bundle", "create", path, "HEAD"], outside.clone()),
        (
            &["checkout-index", "-f", "-a", &into],
            prefix.join("tracked.txt"),
        ),
        (
            &["config", "--global", "a.b", "c"],
            machine.temp.path().join(".gitconfig"),
        ),
    ];
    for (args, file) in cases {
        let before = format!("# before {}\n", args[0]);
        fs::write(&file, &before).expect("write victim");
        let run = machine.guard(args);
        assert_success(&run);
        assert!(
            stderr(&run).contains("copied 1 file(s)"),
            "{args:?}: {}",
            stderr(&run)
        );
        assert_ne!(
            fs::read_to_string(&file).unwrap_or_default(),
            before,
            "{args:?}"
        );

        // Newest first.
        let listed = stdout(&machine.flash("none", &["home"]));
        let id = listed
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .find(|word| word.len() == 64)
            .unwrap_or_else(|| panic!("no id in {listed}"));
        assert_success(&machine.flash("y\n", &["home", "restore", id, "--yes"]));
        assert_eq!(fs::read_to_string(&file).expect("read"), before, "{args:?}");
    }
}

#[test]
fn a_file_inside_the_project_needs_no_copy() {
    let machine = machine();
    machine.write("inside.txt", "old");
    let run = machine.guard(&["diff", "--output=inside.txt"]);
    assert_success(&run);
    assert!(!stderr(&run).contains("copied"), "{}", stderr(&run));
}

#[test]
fn protection_off_does_not_copy_git_output_files() {
    let machine = machine();
    fs::write(machine.home.join("env.sh"), "").expect("mark set up");
    let config = machine.temp.path().join(".gitconfig");
    fs::write(&config, "[user]\n\tname = Before\n").expect("write config");
    fs::write(machine.vault_root().join("DISABLED"), "").expect("turn protection off");

    let run = machine.guard(&["config", "--global", "user.name", "After"]);

    assert_success(&run);
    assert!(
        stderr(&run).contains("protection is OFF"),
        "{}",
        stderr(&run)
    );
    assert!(!stderr(&run).contains("copied"), "{}", stderr(&run));
    assert!(
        fs::read_to_string(config)
            .expect("read config")
            .contains("After")
    );
}
