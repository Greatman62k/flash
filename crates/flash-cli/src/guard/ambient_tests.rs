use super::*;

fn lookup<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
    move |name| {
        vars.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| OsString::from(*value))
    }
}

fn risk(vars: &[(&str, &str)]) -> AmbientRisk {
    risk_from_lookup(&lookup(vars))
}

fn reaching(transport: bool, editor: bool, pager: bool, man: bool) -> Reach<'static> {
    Reach {
        command: "",
        transport,
        editor,
        pager,
        man,
    }
}

#[test]
fn an_empty_environment_has_no_risk() {
    assert_eq!(risk(&[]), AmbientRisk::default());
}

#[test]
fn plain_editors_and_pagers_are_not_a_risk() {
    let editors = ["vim", "/usr/bin/nvim", "code --wait", "true", ":"];
    let pagers = ["less", "less -FRX", "/usr/bin/cat", "true"];
    for name in ["EDITOR", "VISUAL", "GIT_EDITOR", "GIT_SEQUENCE_EDITOR"] {
        for value in editors {
            assert_eq!(
                risk(&[(name, value)]),
                AmbientRisk::default(),
                "{name}={value}"
            );
        }
    }
    for name in ["PAGER", "GIT_PAGER", "MANPAGER"] {
        for value in pagers {
            assert_eq!(
                risk(&[(name, value)]),
                AmbientRisk::default(),
                "{name}={value}"
            );
        }
    }
}

#[test]
fn a_pager_is_not_accepted_as_an_editor_and_the_reverse() {
    assert!(risk(&[("EDITOR", "less")]).editor.is_some());
    assert!(risk(&[("PAGER", "vim")]).pager.is_some());
}

#[test]
fn a_blank_value_is_ignored() {
    let vars = [("PAGER", ""), ("GIT_ASKPASS", ""), ("GIT_TRACE", "")];
    assert_eq!(risk(&vars), AmbientRisk::default());
}

#[test]
fn each_variable_is_filed_under_what_it_can_start() {
    for name in ALWAYS_RISKY {
        assert!(risk(&[(*name, "x")]).always.is_some(), "{name}");
    }
    for name in TRANSPORT_RISKY {
        let found = risk(&[(*name, "x")]);
        assert!(found.transport.is_some(), "{name}");
        assert_eq!(found.always, None, "{name}");
    }
    assert!(risk(&[("EDITOR", "/tmp/e")]).editor.is_some());
    assert!(risk(&[("GIT_PAGER", "/tmp/p")]).pager.is_some());
    assert!(risk(&[("LESSOPEN", "| /tmp/x %s")]).pager.is_some());
    assert!(risk(&[("GIT_MAN_VIEWER", "x")]).man.is_some());
    assert!(risk(&[("MANPAGER", "sh -c x")]).man.is_some());
}

#[test]
fn a_variable_counts_only_for_a_command_that_can_reach_it() {
    let found = risk(&[
        ("GIT_ASKPASS", "/home/me/askpass.sh"),
        ("EDITOR", "/home/me/bin/ed"),
        ("PAGER", "/home/me/bin/pg"),
        ("GIT_MAN_VIEWER", "x"),
    ]);
    assert_eq!(
        found.applying_to(&reaching(false, false, false, false)),
        None
    );
    assert!(
        found
            .applying_to(&reaching(true, false, false, false))
            .is_some()
    );
    assert!(
        found
            .applying_to(&reaching(false, true, false, false))
            .is_some()
    );
    assert!(
        found
            .applying_to(&reaching(false, false, true, false))
            .is_some()
    );
    assert!(
        found
            .applying_to(&reaching(false, false, false, true))
            .is_some()
    );
}

#[test]
fn trace_files_are_a_risk_for_every_command_but_switches_are_not() {
    let file = risk(&[("GIT_TRACE2_EVENT", "/tmp/out")]);
    assert_eq!(file.always, Some(TRACE_REASON));
    assert!(
        file.applying_to(&reaching(false, false, false, false))
            .is_some()
    );
    assert_eq!(risk(&[("GIT_TRACE", "1")]), AmbientRisk::default());
}

#[test]
fn lesspipe_only_accepts_its_usual_shape() {
    assert!(is_lesspipe("| /usr/bin/lesspipe %s"));
    assert!(is_lesspipe("||/usr/bin/lesspipe.sh %s"));
    assert!(is_lesspipe("/usr/bin/lesspipe %s %s"));
    assert!(!is_lesspipe("| /usr/bin/lesspipe %s extra"));
    assert!(!is_lesspipe("| /opt/evil/lesspipe %s"));
    assert!(!is_lesspipe("| %s"));
    assert!(!is_lesspipe(""));
}

#[test]
fn flags_that_run_commands_are_not_harmless() {
    for word in ["-c", "-S", "-cq", "+qa", "--cmd=x", "-u", "evil.vim", "-"] {
        assert!(!is_harmless_flag(word), "{word}");
    }
    for word in ["-R", "-FRX", "--wait", "--no-pager"] {
        assert!(is_harmless_flag(word), "{word}");
    }
}

#[test]
fn programs_must_be_listed_and_in_a_system_directory() {
    assert!(is_listed_program("vim", EDITORS));
    assert!(is_listed_program("/usr/local/bin/vim", EDITORS));
    assert!(!is_listed_program("/tmp/vim", EDITORS));
    assert!(!is_listed_program("/usr/bin/../../tmp/vim", EDITORS));
    assert!(!is_listed_program("./vim", EDITORS));
    assert!(!is_listed_program("sh", EDITORS));
    assert!(!is_listed_program("less", EDITORS));
}

#[test]
fn less_options_are_filed_as_a_pager_and_a_man_viewer_setting() {
    // `less` runs the `+cmd` and `!cmd` it finds in `LESS`, from any pager.
    for value in [
        "+!touch x",
        "-FRX +!x",
        "-k/tmp/keys",
        "-o /tmp/log",
        "-P x",
    ] {
        let found = risk(&[("PAGER", "less"), ("LESS", value)]);
        assert!(found.pager.is_some(), "LESS={value}");
        assert!(found.man.is_some(), "LESS={value}");
        assert_eq!(found.editor, None, "LESS={value}");
    }
}

#[test]
fn usual_less_options_are_not_a_risk() {
    for value in [
        "FRX",
        "-R",
        "-FRX",
        "-iR",
        "-FRX -i",
        "-x4",
        "-j5 -R",
        "-MS",
        "--quit-if-one-screen",
        "--RAW-CONTROL-CHARS -i",
    ] {
        assert_eq!(
            risk(&[("LESS", value)]),
            AmbientRisk::default(),
            "LESS={value}"
        );
    }
}

#[test]
fn bat_pager_follows_the_pager_rule() {
    assert_eq!(risk(&[("BAT_PAGER", "less -RF")]), AmbientRisk::default());
    assert!(risk(&[("BAT_PAGER", "sh -c x")]).pager.is_some());
    assert!(risk(&[("BAT_PAGER", "/tmp/pg")]).pager.is_some());
}
