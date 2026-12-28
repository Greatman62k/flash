use std::process::{Child, Stdio};

use super::*;

fn here(host: &str) -> bool {
    host == "localhost"
}

#[test]
fn only_shells_under_vscode_are_taken_from_ps() {
    let list = "\
    1     0 /sbin/launchd
  100     1 /Applications/Visual Studio Code.app/Contents/MacOS/Electron
  200   100 /Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper.app/x --type=ptyHost
  300   200 /bin/zsh -il
  301   200 -bash
  302   300 /usr/bin/python3 tidy.py
  303   302 sh -c true
  400     1 /Applications/Utilities/Terminal.app/Contents/MacOS/Terminal
  500   400 -zsh
";
    let picked = pick_vscode(&from_ps(list), &here);
    assert_eq!(picked.shells, [300, 301, 303]);
}

#[test]
fn a_multiplexer_or_ssh_client_leads_to_the_shells_behind_it() {
    let list = "\
  100     1 /usr/share/code/code
  300   100 -bash
  301   300 tmux attach
  302   300 ssh -p 22 me@build.example.com
  600     1 tmux new -s work
  601   600 -bash
  700     1 SCREEN -S other
  701   700 /bin/bash
  800     1 sshd: me@pts/5
  801   800 -bash
  900     1 gnome-terminal
  901   900 -bash
";
    let picked = pick_vscode(&from_ps(list), &here);
    assert_eq!(
        picked.shells,
        [300, 601, 701],
        "not the SSH or other shells"
    );
    assert_eq!(picked.remote, ["build.example.com"]);

    let local = list.replace("me@build.example.com", "me@localhost");
    let picked = pick_vscode(&from_ps(&local), &here);
    assert!(picked.shells.contains(&801), "{:?}", picked.shells);
    assert!(picked.remote.is_empty());
}

#[test]
fn without_a_multiplexer_client_other_sessions_are_left_alone() {
    let list = "\
  100     1 /usr/share/code/code
  300   100 -bash
  600     1 tmux new -s work
  601   600 -bash
";
    assert_eq!(pick_vscode(&from_ps(list), &here).shells, [300]);
}

#[test]
fn lsof_output_gives_the_folders() {
    let found: Vec<_> = cwd_lines(b"p300\nfcwd\nn/Users/a/my project\np301\nn/tmp\n").collect();
    assert_eq!(
        found,
        [PathBuf::from("/Users/a/my project"), PathBuf::from("/tmp")]
    );
}

struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The real `ps` and `lsof`, against a shell under a stand-in for VS Code.
#[test]
#[cfg_attr(not(target_os = "macos"), ignore = "Linux uses /proc")]
fn ps_and_lsof_find_a_real_shell() {
    let temp = tempfile::tempdir().expect("temp");
    let folder = temp.path().canonicalize().expect("real").join("in here");
    fs::create_dir_all(&folder).expect("dir");
    // The parent keeps the mark on its command line while the shell runs.
    let parent = Command::new("/bin/sh")
        .args([
            "-c",
            "cd \"$1\" && /bin/sh -c 'sleep 30; true'; true",
            "Code Helper",
        ])
        .arg(&folder)
        .stdout(Stdio::null())
        .spawn()
        .expect("spawn");
    let _parent = Reaped(parent);
    std::thread::sleep(std::time::Duration::from_millis(500));

    let found = vscode(temp.path()).expect("ps and lsof").folders;

    assert!(found.contains(&folder), "{found:?}");
}
