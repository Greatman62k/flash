use super::is_read_only;

#[test]
fn lines_that_only_read_need_no_save() {
    for line in [
        "",
        "ls -la src",
        "/bin/cat Cargo.toml | head -n 20",
        "pwd && ls; echo done",
        "cd src && grep -rn 'fn main' . | wc -l",
        "rg -n TODO src",
        "find . -name '*.rs' -type f",
        "sed -n '1,200p' src/main.rs",
        "sed -n '1,20p;40,$p' src/main.rs",
        "git status --short",
        "git log --oneline | head",
        "cat a 2>/dev/null",
        "ls >/dev/null 2>&1",
        "bash -lc 'ls && cat a'",
        "sh -c -- 'pwd'",
        "if test -f a; then cat a; fi",
        "LANG=C sort a | uniq -c",
        "timeout 5 cat a",
        "command -v cargo",
        "ls | xargs grep -l main",
        "echo $((1 + 2)) $(pwd)",
        "flash status",
        "env",
        "time ls",
        "time -p cat a",
        "uniq -c a",
        "cat a | uniq -",
    ] {
        assert!(is_read_only(line), "{line}");
    }
}

#[test]
fn lines_that_may_change_files_are_saved_first() {
    for line in [
        "rm -rf src",
        "mv a b",
        "find . -delete",
        "find . -name x -exec rm {} +",
        "find . $FLAGS",
        "> file",
        ": > file",
        "echo hi >> file",
        "cat a >| b",
        "ls &> log",
        "ls >& log",
        "cat <> file",
        "tee out < a",
        "diff <(ls) <(ls >list)",
        "make clean",
        "npm ci",
        "python3 -c 'import shutil; shutil.rmtree(\"src\")'",
        "$X reset --hard",
        "$(echo rm) -rf src",
        "echo $(rm -rf src)",
        "echo \"`rm -rf src`\"",
        "echo $((rm -rf src) ; (true))",
        "./cleanup.sh",
        "bash cleanup.sh",
        "sh < cleanup.sh",
        "source env.sh",
        "./ls",
        "/tmp/cat a",
        "sudo ls",
        "env X=1 ls",
        "env -S 'rm -rf src'",
        "eval 'ls'",
        "PATH=. ls",
        "export PATH=.; ls",
        "git diff --output=src/main.rs",
        "git log > src/main.rs",
        "sed -i 's/a/b/' file",
        "sed -n 'w out' file",
        "sed -n '1p' -i file",
        "sort -o a a",
        "sort -uoa a",
        "sort --out=a a",
        "uniq a b",
        "uniq - src/main.rs",
        "uniq -c - out",
        "uniq -- in -out",
        "/usr/bin/time --output=src/main.rs ls",
        "time -osrc/main.rs ls",
        "time -a -o log ls",
        "tree -o out",
        "rg --pre=./x pattern",
        "cat list | xargs rm",
        "echo -delete | xargs find .",
        "flash run -- rm -rf src",
        "nohup ls",
        "bash --rcfile x -ic ls",
        "bash -c -e 'rm -rf src'",
        "ls\nrm -rf src",
        "cat <<EOF\nit's\nEOF\nrm -rf src",
        "echo $'\\'' ; rm -rf src '",
        "echo 'unfinished",
        "echo $(rm -rf src",
        "for f in *; do rm \"$f\"; done",
    ] {
        assert!(!is_read_only(line), "{line}");
    }
}

#[test]
fn a_long_chain_of_wrappers_is_not_taken_for_a_read() {
    assert!(is_read_only("time nice timeout 5 xargs ls"));
    let line = format!("{}ls", "nice ".repeat(100_000));
    assert!(!is_read_only(&line));
}

#[test]
fn patterns_and_subscripts_are_not_read_only() {
    for line in [
        "uniq *.log",
        "uniq ?.log",
        "uniq {a,b}.log",
        "[[ 'a[$(rm f)]' -eq 0 ]]",
        "test -v 'a[$(rm f)]'",
        "printf -v 'a[`rm f`]' x",
    ] {
        assert!(!super::is_read_only(line), "{line}");
    }
    for line in ["uniq a.log", "[ -f a ]", "printf '%s' x"] {
        assert!(super::is_read_only(line), "{line}");
    }
}
