#![forbid(unsafe_code)]

//! Installing, checking and removing the Flash plugin for Hermes.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value as Json;
use yaml_rust2::{Yaml, YamlLoader};

mod agent_hook_util;
mod common;

struct Home {
    _temp: tempfile::TempDir,
    home: PathBuf,
    flash_home: PathBuf,
    trust_dir: PathBuf,
}

impl Home {
    fn new(config: &str) -> Self {
        let (temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
        fs::create_dir_all(home.join(".hermes")).expect("hermes dir");
        let this = Self {
            _temp: temp,
            home,
            flash_home,
            trust_dir,
        };
        fs::write(this.config(), config).expect("write config");
        this
    }

    fn config(&self) -> PathBuf {
        self.home.join(".hermes/config.yaml")
    }

    fn plugin(&self, name: &str) -> PathBuf {
        self.home.join(".hermes/plugins/flash").join(name)
    }

    fn run(&self, answer: &str, args: &[&str]) -> std::process::Output {
        agent_hook_util::run_flash(&self.home, &self.flash_home, &self.trust_dir, answer, args)
    }

    fn setup(&self) {
        common::assert_success(&self.run("n\n", &["setup", "--no-service"]));
    }

    fn text(&self) -> String {
        fs::read_to_string(self.config()).expect("config")
    }

    fn problems(&self) -> Vec<String> {
        let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
        flash_cli::agent_hooks::doctor_problems(&self.home, exe)
    }
}

fn parse(text: &str) -> Yaml {
    YamlLoader::load_from_str(text)
        .expect("valid yaml")
        .into_iter()
        .next()
        .unwrap_or(Yaml::Null)
}

fn enabled(text: &str) -> Vec<String> {
    parse(text)["plugins"]["enabled"]
        .as_vec()
        .map(|list| {
            list.iter()
                .filter_map(|item| item.as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// The shell hook earlier versions of Flash wrote.
const OLD_HOOK: &str = "hooks:\n  pre_tool_call:\n    # flash-agent-hook hermes\n    - matcher: \"terminal\"\n      command: \"'/old/flash' hook --agent hermes\"\n      timeout: 300\n      fail_closed: true\n";

#[test]
fn setup_installs_and_enables_the_plugin_and_uninstall_removes_it() {
    let original = "model: gpt-5\nplugins:\n  enabled:\n  - other\n";
    let hermes = Home::new(original);
    hermes.setup();
    for name in ["__init__.py", "plugin.yaml"] {
        let text = fs::read_to_string(hermes.plugin(name)).expect("plugin file");
        assert!(text.starts_with("# flash-agent-hook hermes\n"), "{text}");
    }
    let script = fs::read_to_string(hermes.plugin("__init__.py")).expect("script");
    let exe = serde_json::to_string(env!("CARGO_BIN_EXE_flash")).expect("quote");
    assert!(script.contains(&exe), "{script}");
    let text = hermes.text();
    assert_eq!(enabled(&text), ["flash", "other"], "{text}");
    assert!(!text.contains("hook --agent hermes"), "{text}");
    assert!(hermes.problems().is_empty(), "{:?}", hermes.problems());

    hermes.setup();
    assert_eq!(hermes.text(), text, "a second setup must change nothing");

    common::assert_success(&hermes.run("y\n", &["uninstall"]));
    assert_eq!(hermes.text(), original);
    assert!(!hermes.home.join(".hermes/plugins/flash").exists());
}

#[test]
fn every_shape_of_the_plugins_setting_keeps_the_rest() {
    for (config, others) in [
        ("", vec![]),
        ("model: gpt-5\n", vec![]),
        ("plugins: {}\nmodel: x\n", vec![]),
        ("plugins:\nmodel: x\n", vec![]),
        ("plugins:\n  enabled: []\nmodel: x\n", vec![]),
        ("plugins:\n  enabled:\nmodel: x\n", vec![]),
        ("plugins:\n  enabled: [a, b]  # mine\n", vec!["a", "b"]),
        ("plugins:\n  disabled:\n    - z\nmodel: x\n", vec![]),
        (
            "plugins:\n    enabled:\n        # first\n        - a\n",
            vec!["a"],
        ),
    ] {
        let hermes = Home::new(config);
        hermes.setup();
        let text = hermes.text();
        let mut expected = vec!["flash"];
        expected.extend(&others);
        assert_eq!(enabled(&text), expected, "{config:?} -> {text}");
        assert_eq!(parse(&text)["model"], parse(config)["model"], "{text}");

        common::assert_success(&hermes.run("y\n", &["uninstall"]));
        let text = hermes.text();
        assert_eq!(enabled(&text), others, "{config:?} -> {text}");
        assert_eq!(parse(&text)["model"], parse(config)["model"], "{text}");
        assert_eq!(
            parse(&text)["plugins"]["disabled"],
            parse(config)["plugins"]["disabled"],
            "{text}"
        );
    }
}

#[test]
fn a_setting_flash_cannot_edit_safely_is_left_alone() {
    let config = "plugins: {enabled: [a]}\n";
    let hermes = Home::new(config);
    let setup = hermes.run("n\n", &["setup", "--no-service"]);
    assert!(!setup.status.success());
    assert!(
        common::stderr(&setup).contains("plugins.enabled"),
        "{}",
        common::stderr(&setup)
    );
    assert_eq!(hermes.text(), config);
}

#[test]
fn setup_replaces_the_old_shell_hook_and_keeps_the_users_hooks() {
    let hermes = Home::new(OLD_HOOK);
    assert!(
        hermes.problems()[0].contains("out of date"),
        "{:?}",
        hermes.problems()
    );
    hermes.setup();
    let text = hermes.text();
    assert!(!text.contains("hooks:"), "{text}");
    assert!(!text.contains("pre_tool_call"), "{text}");
    assert_eq!(enabled(&text), ["flash"]);

    let mine = format!(
        "{OLD_HOOK}    - command: \"echo mine\"\n  pre_llm_call:\n    - command: \"echo llm\"\n"
    );
    let hermes = Home::new(&mine);
    hermes.setup();
    let doc = parse(&hermes.text());
    assert_eq!(
        doc["hooks"]["pre_tool_call"][0]["command"].as_str(),
        Some("echo mine")
    );
    assert!(doc["hooks"]["pre_tool_call"][1].is_badvalue());
    assert_eq!(
        doc["hooks"]["pre_llm_call"][0]["command"].as_str(),
        Some("echo llm")
    );
}

#[test]
fn setup_replaces_an_old_shell_hook_in_any_layout() {
    const HEAD: &str = "model: x\nhooks:\n  pre_tool_call:\n";
    const ADDED: &str = "plugins: # flash-agent-hook hermes\n  enabled: # flash-agent-hook hermes\n    - flash # flash-agent-hook hermes\n";
    let command = "command: \"'/old/flash' hook --agent hermes\"";
    for entry in [
        // v10: no matcher, so that every tool passed.
        format!(
            "    # flash-agent-hook hermes\n    - {command}\n      timeout: 300\n      fail_closed: true\n"
        ),
        format!("    # flash-agent-hook hermes\n    - timeout: 300\n      {command}\n"),
        // Rewritten by Hermes, which drops comments and indents lists its own way.
        format!("  - matcher: terminal\n    {command}\n    fail_closed: true\n"),
        format!("  - {command}\n    timeout: 300\n"),
        "  - command: '''/very/long/folder/flash'' hook --agent\n      hermes'\n    timeout: 300\n"
            .to_string(),
        format!("    - {{{command}, timeout: 300}}\n"),
        format!("    # flash-agent-hook hermes\n    - {command}\n    - {command}\n"),
    ] {
        let config = format!("{HEAD}{entry}");
        let hermes = Home::new(&config);
        hermes.setup();
        let text = hermes.text();
        assert!(!text.contains("--agent"), "{config:?} -> {text}");
        assert!(!text.contains("hooks:"), "{config:?} -> {text}");
        assert_eq!(enabled(&text), ["flash"], "{config:?} -> {text}");
        assert!(hermes.problems().is_empty(), "{:?}", hermes.problems());

        let mine = format!("{HEAD}{entry}  pre_llm_call:\n  - command: echo llm\n# mine\n");
        let hermes = Home::new(&mine);
        hermes.setup();
        let text = hermes.text();
        let doc = parse(&text);
        assert!(doc["hooks"]["pre_tool_call"].is_badvalue(), "{text}");
        assert_eq!(
            doc["hooks"]["pre_llm_call"][0]["command"].as_str(),
            Some("echo llm")
        );
        assert!(text.ends_with(&format!("# mine\n{ADDED}")), "{text}");
        common::assert_success(&hermes.run("y\n", &["uninstall"]));
        assert!(!hermes.text().contains("flash"), "{}", hermes.text());
    }
}

#[test]
fn a_hook_flash_cannot_remove_is_named_in_the_message() {
    let config = "hooks: {pre_tool_call: [{command: \"flash hook --agent hermes\"}]}\n";
    let hermes = Home::new(config);
    let setup = hermes.run("n\n", &["setup", "--no-service"]);
    assert!(!setup.status.success());
    let error = common::stderr(&setup);
    assert!(error.contains("hooks.pre_tool_call"), "{error}");
    assert_eq!(hermes.text(), config);
}

#[test]
fn a_plugin_flash_did_not_write_is_left_alone() {
    let hermes = Home::new("model: x\n");
    fs::create_dir_all(hermes.home.join(".hermes/plugins/flash")).expect("plugin dir");
    fs::write(hermes.plugin("__init__.py"), "# my own\n").expect("write plugin");
    let setup = hermes.run("n\n", &["setup", "--no-service"]);
    assert!(!setup.status.success());
    assert_eq!(
        fs::read_to_string(hermes.plugin("__init__.py")).expect("plugin"),
        "# my own\n"
    );
    assert_eq!(hermes.text(), "model: x\n");
    common::assert_success(&hermes.run("y\n", &["uninstall"]));
    assert!(hermes.plugin("__init__.py").exists());
}

#[test]
fn doctor_reports_a_plugin_that_will_not_run() {
    let hermes = Home::new("model: x\n");
    assert!(hermes.problems()[0].contains("missing"));
    hermes.setup();
    assert!(hermes.problems().is_empty());
    let good = hermes.text();
    let script = fs::read_to_string(hermes.plugin("__init__.py")).expect("script");

    for (config, word) in [
        ("model: x\n".to_string(), "plugins.enabled"),
        (
            format!("{good}  disabled:\n    - flash\n"),
            "plugins.disabled",
        ),
        (format!("{good}{OLD_HOOK}"), "out of date"),
    ] {
        fs::write(hermes.config(), config).expect("write config");
        let problems = hermes.problems();
        assert!(
            problems.iter().any(|p| p.contains(word)),
            "{word}: {problems:?}"
        );
    }
    fs::write(hermes.config(), &good).expect("write config");

    let exe: Json = Json::from(env!("CARGO_BIN_EXE_flash"));
    for (changed, word) in [
        (
            script.replace(&exe.to_string(), "\"/old/flash\""),
            "another Flash binary",
        ),
        (script.replace("\"patch\", ", ""), "out of date"),
    ] {
        assert_ne!(changed, script);
        fs::write(hermes.plugin("__init__.py"), changed).expect("write plugin");
        let problems = hermes.problems();
        assert!(
            problems.iter().any(|p| p.contains(word)),
            "{word}: {problems:?}"
        );
    }
}
