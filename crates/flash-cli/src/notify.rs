//! Desktop notifications from the daemon.
//!
//! The daemon runs outside the agent's channel, so a notification is the one
//! thing an agent that switches protection off cannot hide from the user. Every
//! alert also goes to the daemon's stderr (the service journal) in case no
//! notification service is running.

use std::process::Command;
use std::thread;

/// Show a notification without blocking the daemon.
pub fn send(title: &str, body: &str) {
    eprintln!("flash: daemon: ALERT: {title}: {body}");
    let (title, body) = (single_line(title), single_line(body));
    thread::spawn(move || {
        if let Err(error) = deliver(&title, &body) {
            eprintln!("flash: daemon: could not show a desktop notification: {error}");
        }
    });
}

#[cfg(target_os = "macos")]
fn deliver(title: &str, body: &str) -> std::io::Result<()> {
    let script = applescript(title, body);
    Command::new("osascript")
        .arg("-e")
        .arg(script)
        .status()
        .map(|_| ())
}

#[cfg(not(target_os = "macos"))]
fn deliver(title: &str, body: &str) -> std::io::Result<()> {
    let mut command = Command::new("notify-send");
    command.args(["--app-name=flash", "--urgency=critical", "--", title, body]);
    if let Some(address) = session_bus_fallback() {
        command.env("DBUS_SESSION_BUS_ADDRESS", address);
    }
    command.status().map(|_| ())
}

/// A user service can start without `DBUS_SESSION_BUS_ADDRESS`, and then
/// `notify-send` has no bus to talk to. Point it at the user's session bus.
#[cfg(not(target_os = "macos"))]
fn session_bus_fallback() -> Option<String> {
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(default_runtime_dir)?;
    session_bus_address(
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|value| !value.is_empty()),
        &runtime_dir,
        |path| path.exists(),
    )
}

#[cfg(all(unix, not(target_os = "macos")))]
fn default_runtime_dir() -> Option<std::path::PathBuf> {
    Some(std::path::PathBuf::from(format!(
        "/run/user/{}",
        nix::unistd::Uid::current().as_raw()
    )))
}

#[cfg(all(not(unix), not(target_os = "macos")))]
fn default_runtime_dir() -> Option<std::path::PathBuf> {
    None
}

/// The address to set, or `None` when one is already set or no bus socket is
/// there. A path with characters D-Bus would need to escape is not guessed at.
#[cfg(not(target_os = "macos"))]
fn session_bus_address(
    already_set: bool,
    runtime_dir: &std::path::Path,
    exists: impl Fn(&std::path::Path) -> bool,
) -> Option<String> {
    if already_set {
        return None;
    }
    let bus = runtime_dir.join("bus");
    let text = bus.to_str()?;
    let plain = text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'));
    (plain && exists(&bus)).then(|| format!("unix:path={text}"))
}

#[cfg(any(target_os = "macos", test))]
fn applescript(title: &str, body: &str) -> String {
    let quote = |text: &str| format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""));
    format!(
        "display notification {} with title {}",
        quote(body),
        quote(title)
    )
}

fn single_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applescript_text_cannot_break_out_of_its_quotes() {
        let script = applescript("a\" & (do shell script \"id\") & \"", "b\\");
        assert_eq!(
            script,
            "display notification \"b\\\\\" with title \"a\\\" & (do shell script \\\"id\\\") & \\\"\""
        );
    }

    #[cfg(not(target_os = "macos"))]
    mod session_bus {
        use super::super::session_bus_address;
        use std::path::Path;

        #[test]
        fn an_address_the_service_already_has_is_left_alone() {
            assert_eq!(
                session_bus_address(true, Path::new("/run/user/1000"), |_| true),
                None
            );
        }

        #[test]
        fn the_users_bus_socket_is_used_when_it_exists() {
            assert_eq!(
                session_bus_address(false, Path::new("/run/user/1000"), |path| path
                    == Path::new("/run/user/1000/bus")),
                Some("unix:path=/run/user/1000/bus".to_string())
            );
        }

        #[test]
        fn no_socket_means_no_address() {
            assert_eq!(
                session_bus_address(false, Path::new("/run/user/1000"), |_| false),
                None
            );
        }

        #[test]
        fn a_path_that_needs_escaping_is_not_guessed() {
            assert_eq!(
                session_bus_address(false, Path::new("/run/user/a,b"), |_| true),
                None
            );
        }
    }

    #[test]
    fn control_characters_become_spaces() {
        assert_eq!(single_line("a\nb\tc"), "a b c");
    }
}
