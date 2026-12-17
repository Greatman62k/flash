#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;

use flash_cli::project;
use flash_cli::service::{render_launchd_plist, render_systemd_unit, systemd};
use tempfile::tempdir;

#[test]
fn service_units_configure_login_and_restart() {
    let exec = Path::new("/opt/flash/bin/flash");
    let home = Path::new("/home/user/.local/share/flash");
    let unit = render_systemd_unit(exec, home).expect("render systemd unit");
    assert!(unit.contains("ExecStart=/opt/flash/bin/flash daemon"));
    assert!(unit.contains("Restart=on-failure"));
    assert!(unit.contains("WantedBy=default.target"));
    assert!(unit.contains("FLASH_HOME=/home/user/.local/share/flash"));

    let plist = render_launchd_plist(exec, home).expect("render launchd plist");
    assert!(plist.contains("<string>/opt/flash/bin/flash</string>"));
    assert!(plist.contains("<key>RunAtLoad</key>"));
    assert!(plist.contains("<key>KeepAlive</key>"));
    assert!(plist.contains("<string>/home/user/.local/share/flash</string>"));
}

#[test]
fn systemd_render_escapes_percent_and_rejects_newlines() {
    let exec = Path::new("/opt/flash%h/bin/flash");
    let home = Path::new("/home/user/flash%u");
    let unit = render_systemd_unit(exec, home).expect("render systemd unit");
    assert!(unit.contains("/opt/flash%%h/bin/flash"), "{unit}");
    assert!(unit.contains("FLASH_HOME=/home/user/flash%%u"), "{unit}");
    assert!(render_systemd_unit(Path::new("/opt/flash\n/bin/flash"), home).is_err());
    assert!(render_systemd_unit(exec, Path::new("/home/user/flash\r")).is_err());
}

#[test]
fn launchd_render_escapes_xml_and_rejects_invalid_paths() {
    let exec = Path::new("/opt/flash&bin/flash");
    let home = Path::new("/home/user/<flash>");
    let plist = render_launchd_plist(exec, home).expect("render launchd plist");
    assert!(plist.contains("/opt/flash&amp;bin/flash"), "{plist}");
    assert!(plist.contains("/home/user/&lt;flash&gt;"), "{plist}");
    assert!(render_launchd_plist(Path::new("/opt/flash\n/bin/flash"), home).is_err());
    assert!(render_launchd_plist(exec, Path::new("/home/user/flash\r")).is_err());
}

#[test]
fn systemd_unit_path_respects_xdg_config_home() {
    let home = Path::new("/home/user");
    assert_eq!(
        systemd::unit_path_for(home, Some(Path::new("/tmp/xdg").as_os_str())),
        Path::new("/tmp/xdg/systemd/user/flash.service")
    );
    assert_eq!(
        systemd::unit_path_for(home, None),
        Path::new("/home/user/.config/systemd/user/flash.service")
    );
    assert_eq!(
        systemd::unit_path_for(home, Some(Path::new("relative").as_os_str())),
        Path::new("/home/user/.config/systemd/user/flash.service")
    );
}

#[test]
fn enrolled_projects_are_read_from_vault_metadata() {
    let temp = tempdir().expect("temp dir");
    let flash_home = temp.path().join("flash-home");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault_root = flash_home.join("projects/test-project");
    fs::create_dir_all(&vault_root).expect("create vault dir");
    project::write_workspace(&vault_root, &workspace).expect("write workspace");

    let enrolled = project::enrolled_projects(&flash_home).expect("enrolled projects");
    assert_eq!(enrolled.len(), 1);
    assert_eq!(enrolled[0].vault_root, vault_root);
    assert_eq!(enrolled[0].workspace, workspace);
}
