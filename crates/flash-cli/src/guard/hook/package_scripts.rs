//! The `package.json` scripts that npm, pnpm, yarn and bun run, read as the
//! shell lines they are.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::parse;
use super::scripts::{go_to, small_text};

/// Options that name the package folder.
const FOLDER: &[&str] = &["--prefix", "--cwd", "--dir", "-C"];

/// Options whose next word is not the script.
const TAKES_ONE: &[&str] = &["--filter", "--loglevel", "--reporter", "--workspace", "-F"];

const ON_INSTALL: &[&str] = &["preinstall", "install", "postinstall", "prepare"];

const ON_PUBLISH: &[&str] = &[
    "prepublishOnly",
    "prepack",
    "prepare",
    "postpack",
    "publish",
    "postpublish",
];

/// The scripts `program` runs when given `args` in `cwd`, and the folder of
/// their package.
pub(super) fn lines(program: &str, args: &[String], cwd: &Path) -> Option<(String, PathBuf)> {
    let (words, folder) = asked(program, args, cwd);
    let package = folder
        .ancestors()
        .find(|dir| dir.join("package.json").is_file())?;
    let text = small_text(&package.join("package.json"))?;
    let json: Value = serde_json::from_str(&text).ok()?;
    let scripts = json.get("scripts")?.as_object()?;
    let asks = |arg: &String| matches!(arg.as_str(), "--version" | "--help" | "-v" | "-h");
    if words.is_empty() && args.iter().any(asks) {
        return None;
    }
    let body: String = wanted(program, &words, scripts)
        .iter()
        .filter_map(|name| scripts.get(name)?.as_str())
        .map(|script| format!("{}{script}\n", go_to(package)))
        .collect();
    (!body.is_empty()).then(|| (body, package.to_path_buf()))
}

/// The words that are not options, and the folder they apply to.
fn asked<'a>(program: &str, args: &'a [String], cwd: &Path) -> (Vec<&'a str>, PathBuf) {
    let mut words = Vec::new();
    let mut folder = cwd.to_path_buf();
    let mut rest = args.iter().map(String::as_str);
    while let Some(word) = rest.next() {
        // What follows is handed to the script.
        if word == "--" {
            break;
        }
        let (option, joined) = match word.split_once('=') {
            Some((option, value)) => (option, Some(value)),
            None => (word, None),
        };
        if FOLDER.contains(&option) {
            let value = joined.or_else(|| rest.next());
            if let Some(path) = value.and_then(|value| parse::expand(&folder, value)) {
                folder = path;
            }
        } else if TAKES_ONE.contains(&word) || (program == "npm" && word == "-w") {
            rest.next();
        } else if !word.starts_with('-') {
            words.push(word);
        }
    }
    (words, folder)
}

/// The names of the scripts that run, in order.
fn wanted(program: &str, words: &[&str], scripts: &Map<String, Value>) -> Vec<String> {
    let fixed = |names: &[&str]| names.iter().map(ToString::to_string).collect();
    let around = |name: &str| {
        vec![
            format!("pre{name}"),
            name.to_string(),
            format!("post{name}"),
        ]
    };
    let Some(&first) = words.first() else {
        // A bare `yarn` installs.
        return if program == "yarn" {
            fixed(ON_INSTALL)
        } else {
            Vec::new()
        };
    };
    match first {
        "run" | "run-script" | "rum" | "urn" => words.get(1).map_or_else(Vec::new, |n| around(n)),
        "install" | "i" | "ci" | "add" | "install-test" | "it" => fixed(ON_INSTALL),
        "pack" | "publish" => fixed(ON_PUBLISH),
        // `bun test` is bun's own test runner.
        "test" if program == "bun" => Vec::new(),
        "t" | "tst" => around("test"),
        "restart" if !scripts.contains_key("restart") => {
            [around("stop"), around("restart"), around("start")].concat()
        }
        "test" | "start" | "stop" | "restart" => around(first),
        // The others run a script by its name alone.
        name if program != "npm" => around(name),
        _ => Vec::new(),
    }
}
