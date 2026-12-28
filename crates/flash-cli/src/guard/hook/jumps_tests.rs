use super::*;

fn shell(text: &str) -> Shell {
    let mut shell = Shell::default();
    shell.read(text);
    shell
}

#[test]
fn functions_and_aliases_are_read_from_start_up_files() {
    let shell = shell(concat!(
        "export WORK=~/work\n",
        "alias api='cd ~/work/api'\n",
        "proj() { cd \"$WORK/$1\"; }\n",
        "function up {\n  cd ..\n}\n",
        "mk ()\n{\n  mkdir -p \"$1\" && cd \"$1\"\n}\n",
        "function web\n  if true\n    cd ~/web\n  end\nend\n",
    ));
    for name in ["api", "proj", "up", "mk", "web"] {
        assert!(shell.functions.contains_key(name), "{name}");
    }
    let body = substitute(&shell.functions["proj"], &["app".to_string()], &shell);
    assert_eq!(body.trim(), "cd \"~/work/app\";");
    assert!(shell.functions["web"].contains("cd ~/web"));
    assert!(!shell.functions["web"].trim_end().ends_with("end\nend"));
}

#[test]
fn renamed_jump_commands_are_noticed() {
    let shell = shell("eval \"$(zoxide init bash --cmd j)\"\n");
    assert_eq!(shell.jumps, ["j", "ji"]);
}

#[test]
fn a_zoxide_database_is_read() {
    let mut bytes = 3u32.to_le_bytes().to_vec();
    bytes.extend(1u64.to_le_bytes());
    bytes.extend(4u64.to_le_bytes());
    bytes.extend(b"/tmp");
    bytes.extend(2.5f64.to_le_bytes());
    bytes.extend(7u64.to_le_bytes());
    assert_eq!(zoxide_entries(&bytes), [(PathBuf::from("/tmp"), 2.5, 7)]);
    // A cut or foreign file gives nothing, and does not fail.
    assert!(zoxide_entries(&bytes[..20]).is_empty());
    assert!(zoxide_entries(b"junk").is_empty());
}
