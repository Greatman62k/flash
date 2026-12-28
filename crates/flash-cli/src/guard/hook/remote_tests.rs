use super::*;

fn words(line: &str) -> Vec<String> {
    line.split_whitespace().map(ToOwned::to_owned).collect()
}

#[test]
fn the_host_and_command_of_ssh_are_told_apart() {
    let args = words("-p 2222 -i key -o A=b me@[::1] -T rm x");
    let (host, command) = destination(&args).expect("host");
    assert_eq!((host.as_str(), command), ("::1", &words("rm x")[..]));
    let args = words("ssh://me@build:22");
    assert_eq!(destination(&args).expect("host").0, "build");
    assert!(destination(&words("-V")).is_none());
}

#[test]
fn keys_become_the_text_that_is_typed() {
    let mut out = Vec::new();
    tmux(
        &[
            "-L",
            "work",
            "send-keys",
            "-t",
            "a:1",
            "rm",
            "Space",
            "-r x",
            "Enter",
        ]
        .map(String::from),
        Path::new("/"),
        &mut out,
    );
    assert!(matches!(&out[..], [Inner::Keys { text }] if text == "rm -r x\n"));
}
