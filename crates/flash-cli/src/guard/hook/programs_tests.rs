use super::*;

struct Tree {
    _temp: tempfile::TempDir,
    home: PathBuf,
    work: PathBuf,
}

fn tree() -> Tree {
    let temp = tempfile::tempdir().expect("temp");
    let home = temp.path().canonicalize().expect("real");
    let work = home.join("work");
    fs::create_dir_all(work.join("tools")).expect("dir");
    fs::create_dir_all(home.join("other")).expect("dir");
    fs::write(home.join("other/notes.txt"), "n").expect("file");
    Tree {
        _temp: temp,
        home,
        work,
    }
}

fn ran(tree: &Tree, file: &str, code: &str, program: &str) -> Programs {
    fs::write(tree.work.join(file), code).expect("script");
    programs(&format!("{program} {file}"), &tree.work, &tree.home)
}

fn goes_to(found: &Programs, dir: &Path) -> bool {
    found.lines.iter().any(|(_, cwd)| cwd == dir)
}

#[test]
fn a_chdir_in_each_language_is_followed() {
    let tree = tree();
    let other = tree.home.join("other");
    for (file, program, code) in [
        ("a.py", "python3", "import os\nos.chdir('../other')\n"),
        (
            "b.py",
            "python3",
            "import os\n# don't\nos.chdir(os.path.expanduser('~/other'))\n",
        ),
        ("c.js", "node", "process.chdir(\"../other\"); // it's\n"),
        ("d.rb", "ruby", "Dir.chdir '../other'\n"),
        (
            "e.pl",
            "perl",
            "chdir \"$ENV{HOME}/nothing\"; chdir('../other');\n",
        ),
        (
            "tools/f.py",
            "python3",
            "import os\nos.chdir(os.path.join(os.path.dirname(__file__), '../../other'))\n",
        ),
        (
            "g.py",
            "python3",
            "import subprocess\nsubprocess.run(['make', 'x'], cwd='../other')\n",
        ),
    ] {
        let found = ran(&tree, file, code, program);
        assert!(goes_to(&found, &other), "{file}: {:?}", found.lines);
    }
}

#[test]
fn files_are_named_only_by_a_program_that_can_change_them() {
    let tree = tree();
    let reads = ran(
        &tree,
        "r.py",
        "print(open('../other/notes.txt').read())\n",
        "python3",
    );
    assert!(reads.lines.is_empty(), "{:?}", reads.lines);
    let removes = ran(
        &tree,
        "w.py",
        "import os\nos.remove('../other/notes.txt')\n",
        "python3",
    );
    assert!(removes.lines[0].0.contains("../other/notes.txt"));
}

#[test]
fn a_folder_that_cannot_be_worked_out_is_said() {
    let tree = tree();
    let found = ran(
        &tree,
        "v.py",
        "import os, sys\nos.chdir(sys.argv[1])\nos.remove('x')\n",
        "python3",
    );
    assert!(found.lost);
}

#[test]
fn commands_a_program_starts_are_read_as_lines() {
    let tree = tree();
    let found = ran(
        &tree,
        "s.py",
        "import os\nos.system('cd ../other && rm notes.txt')\n",
        "python3",
    );
    assert!(
        found
            .lines
            .iter()
            .any(|(line, _)| line == "cd ../other && rm notes.txt")
    );
}
