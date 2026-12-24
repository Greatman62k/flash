//! The managed shell hook block disappearing from a shell file.

use super::*;
use crate::setup::managed_block;

const GONE: &str = "Flash shell hook was removed";

impl Fixture {
    /// The block `flash setup` writes for this home.
    fn block(&self) -> Vec<u8> {
        managed_block(&self.home.join("env.sh")).expect("block")
    }

    fn shell_file(&self, name: &str) -> PathBuf {
        self._temp.path().join(name)
    }

    fn write_hooked(&self, name: &str) -> PathBuf {
        let file = self.shell_file(name);
        let mut bytes = b"export EDITOR=vi\n".to_vec();
        bytes.extend_from_slice(&self.block());
        bytes.push(b'\n');
        fs::write(&file, bytes).expect("shell file");
        file
    }

    fn watch(&mut self, files: &[&PathBuf]) {
        self.alerts
            .watch_shell_files(files.iter().map(|f| (*f).clone()).collect());
    }

    fn passes(&mut self, count: usize) {
        for _ in 0..count {
            self.tick();
        }
    }
}

#[test]
fn a_removed_hook_is_announced_once_and_names_the_file() {
    let mut f = fixture();
    let bashrc = f.write_hooked(".bashrc");
    let zshrc = f.write_hooked(".zshrc");
    f.watch(&[&bashrc, &zshrc]);
    f.passes(2);
    assert!(f.titles().is_empty(), "{:?}", f.titles());

    fs::write(&bashrc, b"export EDITOR=vi\n").expect("remove hook");
    f.passes(4);
    assert_eq!(f.titles(), [GONE]);
    let text = f.seen.borrow()[0].1.clone();
    assert!(text.contains(&body(&bashrc)), "{text}");
    assert!(text.contains("flash setup"), "{text}");
}

#[test]
fn a_deleted_file_and_an_edited_block_count_as_removed() {
    let mut f = fixture();
    let bashrc = f.write_hooked(".bashrc");
    let zshrc = f.write_hooked(".zshrc");
    f.watch(&[&bashrc, &zshrc]);
    f.tick();
    fs::remove_file(&bashrc).expect("delete");
    let edited = fs::read_to_string(&zshrc)
        .expect("read")
        .replace("\ntest -f ", "\n# test -f ");
    fs::write(&zshrc, edited).expect("comment out");
    f.passes(2);
    assert_eq!(f.titles(), [GONE, GONE]);
}

#[test]
fn a_file_missing_for_one_pass_only_is_not_announced() {
    let mut f = fixture();
    let bashrc = f.write_hooked(".bashrc");
    f.watch(&[&bashrc]);
    f.tick();
    fs::remove_file(&bashrc).expect("editor replaces the file");
    f.tick();
    f.write_hooked(".bashrc");
    f.passes(2);
    fs::remove_file(&bashrc).expect("again");
    f.tick();
    f.write_hooked(".bashrc");
    f.tick();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
}

#[test]
fn a_hook_removed_while_the_service_was_stopped_is_announced() {
    let mut f = fixture();
    let bashrc = f.write_hooked(".bashrc");
    f.watch(&[&bashrc]);
    f.tick();
    fs::write(&bashrc, b"").expect("remove hook");
    f.restart();
    f.watch(&[&bashrc]);
    f.passes(3);
    assert_eq!(f.titles(), [GONE]);
    // Said once: another restart stays quiet.
    f.restart();
    f.watch(&[&bashrc]);
    f.passes(3);
    assert!(f.titles().is_empty(), "{:?}", f.titles());
}

#[test]
fn a_file_that_never_had_this_homes_hook_is_left_alone() {
    let mut f = fixture();
    let plain = f.shell_file(".bashrc");
    fs::write(&plain, b"export EDITOR=vi\n").expect("plain");
    let other = f.shell_file(".zshrc");
    let block = managed_block(Path::new("/somewhere/else/env.sh")).expect("block");
    fs::write(&other, block).expect("another home's hook");
    let missing = f.shell_file(".zprofile");
    f.watch(&[&plain, &other, &missing]);
    f.passes(2);
    fs::write(&plain, b"").expect("edit");
    fs::write(&other, b"").expect("edit");
    f.passes(3);
    assert!(f.titles().is_empty(), "{:?}", f.titles());
}

#[test]
fn a_restored_hook_is_watched_again() {
    let mut f = fixture();
    let bashrc = f.write_hooked(".bashrc");
    f.watch(&[&bashrc]);
    f.tick();
    fs::write(&bashrc, b"").expect("remove");
    f.passes(2);
    f.write_hooked(".bashrc");
    f.tick();
    fs::write(&bashrc, b"").expect("remove again");
    f.passes(2);
    assert_eq!(f.titles(), [GONE, GONE]);
}

#[test]
fn a_shell_file_replaced_by_something_unreadable_as_a_file_is_announced() {
    let mut f = fixture();
    let bashrc = f.write_hooked(".bashrc");
    f.watch(&[&bashrc]);
    f.tick();
    fs::remove_file(&bashrc).expect("remove");
    std::os::unix::fs::symlink("/dev/zero", &bashrc).expect("device in its place");
    f.passes(2);
    assert_eq!(f.titles(), [GONE]);
}

#[test]
fn a_hook_from_an_earlier_version_is_not_reported_as_removed() {
    let mut f = fixture();
    let env = f.home.join("env.sh").display().to_string();
    let env_fish = f.home.join("env.fish").display().to_string();
    let bashrc = f.shell_file(".bashrc");
    let fish = f.shell_file("flash.fish");
    let old_sh = format!("# >>> flash >>>\n. '{env}'\nexport BASH_ENV='{env}'\n# <<< flash <<<\n");
    let old_fish = format!(
        "# >>> flash >>>\nsource '{env_fish}'\nset -gx BASH_ENV '{env}'\n# <<< flash <<<\n"
    );
    fs::write(&bashrc, old_sh).expect("old sh hook");
    fs::write(&fish, old_fish).expect("old fish hook");
    f.watch(&[&bashrc, &fish]);
    f.passes(3);
    assert!(f.titles().is_empty(), "{:?}", f.titles());

    // It is still watched: taking it out is announced.
    fs::write(&bashrc, b"").expect("remove");
    f.passes(2);
    assert_eq!(f.titles(), [GONE]);
}
