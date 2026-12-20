use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

use super::classify::{Classification, effective_working_dir, global_options};
use super::config::{GitConfig, os_string_from_bytes};
use super::options::parse_args;

/// Read-only commands and commands that do not mutate workspace files.
pub(super) const SAFE_COMMANDS: &[&str] = &[
    "add",
    "annotate",
    "blame",
    "cat-file",
    "check-attr",
    "check-ignore",
    "check-mailmap",
    "check-ref-format",
    "cherry",
    "clone",
    "column",
    "config",
    "count-objects",
    "describe",
    "diff-files",
    "diff-index",
    "diff-tree",
    "for-each-ref",
    "fsck",
    "fsck-objects",
    "get-tar-commit-id",
    "grep",
    "help",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge-base",
    "merge-tree",
    "name-rev",
    "patch-id",
    "push",
    "range-diff",
    "rev-list",
    "rev-parse",
    "shortlog",
    "show-branch",
    "show-index",
    "show-ref",
    "status",
    "stripspace",
    "var",
    "verify-pack",
    "version",
    "whatchanged",
];

pub(super) fn classify_sparse_checkout(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &[], &[]);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("list") => Classification::allow("sparse-checkout list"),
        _ => Classification::guard("sparse-checkout"),
    }
}

pub(super) fn classify_symbolic_ref(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &[], &['m']);
    if parsed.has_short('d') || parsed.has_long("delete") || parsed.positional_count() >= 2 {
        Classification::guard("symbolic-ref write")
    } else {
        Classification::allow("symbolic-ref read")
    }
}

pub(super) fn classify_remote(args: &[OsString], config: &GitConfig) -> Classification {
    let parsed = parse_args(args, &[], &[]);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some(
            "add" | "rename" | "remove" | "rm" | "set-head" | "set-branches" | "set-url" | "prune",
        ) => Classification::guard("remote configuration or ref mutation"),
        Some("update")
            if parsed.has_short('p')
                || parsed.has_long("prune")
                || config.fetch_risk().is_some() =>
        {
            Classification::guard("remote update prune")
        }
        Some("show" | "get-url") | None => Classification::allow("remote inspection"),
        Some("update") => Classification::allow("remote update"),
        _ => Classification::guard("unclassified remote operation"),
    }
}

pub(super) fn classify_fetch(args: &[OsString], config: &GitConfig) -> Classification {
    let parsed = parse_args(
        args,
        &[
            "upload-pack",
            "jobs",
            "depth",
            "shallow-since",
            "shallow-exclude",
            "deepen",
            "refmap",
            "server-option",
            "negotiation-tip",
            "filter",
        ],
        &['j', 'o'],
    );
    let custom_refmap = parsed.has_long("refmap");
    let force_flag = parsed.has_short('f')
        || parsed.has_short('p')
        || parsed.has_short('P')
        || parsed.has_short('u')
        || parsed.has_long("force")
        || parsed.has_long("prune")
        || parsed.has_long("prune-tags")
        || parsed.has_long("update-head-ok")
        || parsed.has_long("stdin")
        || parsed.has_long("auto-gc")
        || parsed.has_long("auto-maintenance");
    let shallow_write = parsed.has_long("depth")
        || parsed.has_long("shallow-since")
        || parsed.has_long("shallow-exclude")
        || parsed.has_long("deepen")
        || parsed.has_long("unshallow")
        || parsed.has_long("update-shallow")
        || parsed.has_long("shallow-submodules");
    let metadata_write = parsed.has_long("write-commit-graph")
        || parsed.has_long("prefetch")
        || parsed.has_long("keep")
        || parsed.has_long("recurse-submodules");
    // A leading `+` forces a ref update, even when it is the only argument.
    let custom_refspec = parsed.positional_count() > 1
        || parsed
            .first_positional()
            .is_some_and(|spec| spec.as_encoded_bytes().first() == Some(&b'+'));
    let custom_transport = parsed
        .first_positional()
        .map(|remote| config.rewrite_url(remote))
        .is_some_and(|remote| is_external_remote_helper(&remote));
    if parsed.has_long("upload-pack") {
        Classification::guard("custom fetch upload-pack command")
    } else if parsed.has_long("multiple") {
        Classification::guard("multiple fetch remotes cannot be resolved safely")
    } else if parsed.has_long("verify-signatures") {
        Classification::guard("fetch signature verification may execute external signer")
    } else if shallow_write || metadata_write {
        Classification::guard("fetch metadata or submodule write")
    } else if parsed.has_long("set-upstream") {
        Classification::guard("fetch set-upstream configuration write")
    } else if force_flag || custom_refmap || config.fetch_risk().is_some() || custom_refspec {
        Classification::guard("fetch ref or metadata mutation")
    } else if custom_transport {
        Classification::guard("custom fetch transport helper")
    } else {
        Classification::allow("fetch")
    }
}

pub(super) fn classify_notes(args: &[OsString]) -> Classification {
    let parsed = parse_args(
        args,
        &["ref", "message", "file", "reuse-message", "reedit-message"],
        &['m', 'F', 'c', 'C'],
    );
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("list" | "show" | "get-ref") => Classification::allow("notes inspection"),
        _ => Classification::guard("notes mutation or unclassified operation"),
    }
}

pub(super) fn classify_clean(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["exclude", "exclude-from"], &['e']);
    if (parsed.has_long("dry-run") || parsed.has_short('n')) && !parsed.has_negated_long("dry-run")
    {
        Classification::allow("clean dry run")
    } else {
        Classification::guard("clean")
    }
}

pub(super) fn classify_mv(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &[], &[]);
    let dry_run = (parsed.has_long("dry-run") || parsed.has_short('n'))
        && !parsed.has_negated_long("dry-run");
    let force = parsed.has_long("force") || parsed.has_short('f');
    if force && !dry_run {
        Classification::guard("mv force")
    } else {
        Classification::allow("mv")
    }
}

pub(super) fn classify_stash(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["message"], &['m']);
    if parsed.has_long("output") {
        return Classification::guard("stash output file");
    }
    match parsed
        .first_positional_before_separator()
        .and_then(OsStr::to_str)
    {
        Some("list" | "show") => Classification::allow("stash inspection"),
        _ => Classification::guard("stash"),
    }
}

pub(super) fn classify_commit(args: &[OsString]) -> Classification {
    let parsed = parse_args(
        args,
        &[
            "message",
            "file",
            "reuse-message",
            "reedit-message",
            "fixup",
            "squash",
            "author",
            "date",
            "template",
            "cleanup",
            "trailer",
            "pathspec-from-file",
        ],
        &['m', 'F', 'C', 'c', 't'],
    );
    if parsed.has_long("amend") {
        Classification::guard("commit amend")
    } else if parsed.has_short('S') || parsed.has_long("gpg-sign") {
        Classification::guard("signed commit may execute external signer")
    } else if parsed.has_short('c') || parsed.has_long("reedit-message") || parsed.has_long("edit")
    {
        Classification::guard("commit may launch the configured editor")
    } else if !parsed.has_short('m')
        && !parsed.has_short('F')
        && !parsed.has_short('C')
        && !parsed.has_long("message")
        && !parsed.has_long("file")
        && !parsed.has_long("reuse-message")
    {
        // Without an explicit message/file/reused message Git opens the
        // configured editor (or its platform default), even when EDITOR and
        // core.editor are unset. Treat that as external command execution.
        Classification::guard("commit may launch the default editor")
    } else {
        Classification::allow("commit with non-interactive message")
    }
}

pub(super) fn classify_tag(args: &[OsString]) -> Classification {
    let parsed = parse_args(
        args,
        &[
            "message",
            "file",
            "sort",
            "format",
            "points-at",
            "contains",
            "no-contains",
            "merged",
            "no-merged",
        ],
        &['m', 'F', 'u'],
    );
    if parsed.has_short('d')
        || parsed.has_short('f')
        || parsed.has_long("delete")
        || parsed.has_long("force")
    {
        Classification::guard("tag delete or force")
    } else if parsed.has_short('s')
        || parsed.has_short('u')
        || parsed.has_long("sign")
        || parsed.has_long("local-user")
        || parsed.has_short('v')
        || parsed.has_long("verify")
    {
        Classification::guard("tag signing or verification may execute external program")
    } else if parsed.has_short('l')
        || parsed.has_long("list")
        || parsed.first_positional().is_none()
    {
        Classification::allow("tag listing")
    } else {
        Classification::guard("tag creation may execute hooks or modify refs")
    }
}

pub(super) fn classify_reflog(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["date", "format"], &[]);
    if parsed.has_long("output") {
        return Classification::guard("reflog output file");
    }
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("expire" | "delete" | "drop" | "write") => Classification::guard("reflog rewrite"),
        _ => Classification::allow("reflog inspection"),
    }
}

pub(super) fn classify_worktree(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["reason", "expire", "orphan"], &['b', 'B']);
    match parsed
        .first_positional_before_separator()
        .and_then(OsStr::to_str)
    {
        // Even an explicitly detached worktree mutates .git/worktrees, checks
        // out files in a destination directory, and may run post-checkout.
        // Checkpointing only the source repository is insufficient when the
        // destination is outside it, so all adds require the destination-aware
        // guard path in run.rs.
        Some("add") => Classification::guard("worktree add writes metadata and destination files"),
        Some("list") | None => Classification::allow("worktree inspection"),
        Some("remove") => Classification::guard("worktree remove"),
        Some("move" | "prune" | "repair" | "lock" | "unlock") => {
            Classification::guard("worktree mutation")
        }
        _ => Classification::guard("unclassified worktree operation"),
    }
}

/// Classify `git push`. Pushing to a remote only changes the remote, so it is
/// allowed. Pushing into the repository the command runs in (`git push . :branch`,
/// `git push -f . a:b`, a remote whose URL is this repository) deletes or
/// overwrites local branches and tags, so it is guarded like `branch -D`.
pub(super) fn classify_push(
    args: &[OsString],
    config: &GitConfig,
    prefix: &[OsString],
) -> Classification {
    let parsed = parse_args(
        args,
        &[
            "repo",
            "receive-pack",
            "exec",
            "push-option",
            "recurse-submodules",
        ],
        &['o'],
    );
    if parsed.has_short('u') || parsed.has_long("set-upstream") {
        return Classification::guard("push set-upstream configuration write");
    }
    if parsed.has_long("recurse-submodules") {
        return Classification::guard("recursive submodule push cannot be resolved safely");
    }
    if parsed.has_long("signed") {
        return Classification::guard("signed push may execute external signer");
    }
    if parsed.has_long("receive-pack") || parsed.has_long("exec") {
        return Classification::guard("custom push receive-pack command");
    }

    // Do not guess the default remote. Git's choice depends on the current
    // branch, pushRemote, remote.pushDefault, branch.remote, and push.default.
    // GitConfig resolves the branch-specific remote; if it is unavailable,
    // fail closed rather than assuming origin.
    let explicit = parsed
        .long_values("repo")
        .flatten()
        .next()
        .or_else(|| parsed.first_positional());
    let (targets, allow_push_instead_of): (Vec<OsString>, bool) = if let Some(name) = explicit {
        match config.remote_push_urls_with_policy(name) {
            Some((urls, allow_push_rewrite)) => (urls, allow_push_rewrite),
            None => (vec![name.to_os_string()], true),
        }
    } else {
        let Some(default) = config.effective_push_remote() else {
            return Classification::guard("push destination cannot be resolved safely");
        };
        let Some((urls, allow_push_rewrite)) = config.remote_push_urls_with_policy(&default) else {
            return Classification::guard("configured push remote has no resolvable URL");
        };
        (urls, allow_push_rewrite)
    };
    if targets.is_empty() {
        return Classification::guard("push destination has no URL");
    }
    let Ok(cwd) = effective_working_dir(&global_options(prefix)) else {
        return Classification::guard("push working directory unresolved");
    };
    let root = repository_root(&cwd);
    for raw_target in &targets {
        let target = config.rewrite_push_url_with_policy(raw_target, allow_push_instead_of);
        if is_external_remote_helper(&target) {
            return Classification::guard("custom push transport helper");
        }
        let Some(path) = local_push_path(&target, &cwd) else {
            // Explicit network transports are remote. Unknown schemes and
            // helper syntaxes are not assumed safe.
            if is_known_network_remote(&target) {
                continue;
            }
            return Classification::guard("push destination type is ambiguous");
        };
        let (Some(root), Ok(canonical)) = (root.as_deref(), fs::canonicalize(&path)) else {
            return Classification::guard("local push destination cannot be resolved");
        };
        let same_repository = canonical.starts_with(root)
            || match local_repository_common_dir(&canonical) {
                Ok(Some(target_common)) => {
                    let Some(current_common) = config
                        .common_git_dir()
                        .and_then(|current| fs::canonicalize(current).ok())
                    else {
                        return Classification::guard(
                            "current repository identity cannot be resolved",
                        );
                    };
                    current_common == target_common
                }
                Ok(None) => false,
                Err(()) => {
                    return Classification::guard("local push repository identity is ambiguous");
                }
            };
        if same_repository {
            return Classification::guard("push into this repository");
        }
    }
    Classification::allow("push to resolved remote")
}

/// The working tree that contains `cwd`: the nearest ancestor with a `.git` entry.
fn repository_root(cwd: &Path) -> Option<PathBuf> {
    let start = fs::canonicalize(cwd).ok()?;
    start
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Resolve the common Git directory for an existing local repository. This
/// follows linked-worktree `.git` files and their `commondir` pointers.
/// `Err(())` means the path advertises Git metadata but it could not be
/// resolved safely; callers must fail closed in that case.
fn local_repository_common_dir(path: &Path) -> Result<Option<PathBuf>, ()> {
    let git_entry = path.join(".git");
    let metadata = match fs::symlink_metadata(&git_entry) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Err(()),
    };

    let git_dir = if let Some(metadata) = metadata {
        if metadata.is_dir() {
            fs::canonicalize(&git_entry).map_err(|_| ())?
        } else if metadata.is_file() {
            let contents = fs::read_to_string(&git_entry).map_err(|_| ())?;
            let value = contents.trim().strip_prefix("gitdir:").ok_or(())?.trim();
            if value.is_empty() {
                return Err(());
            }
            let pointed = PathBuf::from(value);
            let pointed = if pointed.is_absolute() {
                pointed
            } else {
                path.join(pointed)
            };
            fs::canonicalize(pointed).map_err(|_| ())?
        } else {
            return Err(());
        }
    } else if path.join("commondir").is_file()
        && path.join("gitdir").is_file()
        && path.join("HEAD").is_file()
    {
        // A linked-worktree administrative directory can itself be used as
        // a local push destination. It has no `objects/` or `config`, so the
        // bare-repository check below would otherwise miss that it shares
        // refs and objects with the current repository.
        fs::canonicalize(path).map_err(|_| ())?
    } else if path.join("HEAD").is_file()
        && path.join("config").is_file()
        && path.join("objects").is_dir()
    {
        // Bare repository.
        fs::canonicalize(path).map_err(|_| ())?
    } else if path.join("commondir").exists()
        || path.join("gitdir").exists()
        || path.join("HEAD").exists()
    {
        // Git metadata is present, but the directory does not have a
        // recognized, internally consistent repository shape. Do not treat
        // an unrecognized metadata directory as an ordinary remote.
        return Err(());
    } else {
        return Ok(None);
    };

    let common_file = git_dir.join("commondir");
    let common = match fs::read_to_string(&common_file) {
        Ok(value) => {
            let value = value.trim();
            if value.is_empty() {
                return Err(());
            }
            let pointed = PathBuf::from(value);
            let pointed = if pointed.is_absolute() {
                pointed
            } else {
                git_dir.join(pointed)
            };
            fs::canonicalize(pointed).map_err(|_| ())?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => git_dir,
        Err(_) => return Err(()),
    };
    Ok(Some(common))
}

/// The filesystem path a local push URL names, or `None` for URL transports.
fn local_push_path(target: &OsStr, cwd: &Path) -> Option<PathBuf> {
    let bytes = target.as_encoded_bytes();
    let rest = if let Some(rest) = bytes.strip_prefix(b"file://") {
        // Accept file:///absolute/path and file://localhost/absolute/path.
        // A non-empty authority is a host, not a filesystem path; reject it
        // rather than resolving it relative to the current directory.
        if let Some(rest) = rest.strip_prefix(b"localhost/") {
            let mut path = b"/".to_vec();
            path.extend_from_slice(rest);
            return Some(PathBuf::from(os_string_from_bytes(&path)));
        }
        if !rest.starts_with(b"/") {
            return None;
        }
        rest
    } else {
        if bytes.windows(3).any(|window| window == b"://") {
            return None;
        }
        // On Windows, `C:\repo` is a local drive path, not scp syntax.
        let windows_drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\');
        // scp-like `host:path`: a colon before any slash denotes a remote.
        let colon = bytes.iter().position(|byte| *byte == b':');
        let slash = bytes.iter().position(|byte| *byte == b'/');
        if !windows_drive && colon.is_some_and(|colon| slash.is_none_or(|slash| colon < slash)) {
            return None;
        }
        bytes
    };
    let path = PathBuf::from(os_string_from_bytes(rest));
    Some(if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    })
}

fn is_known_network_remote(target: &OsStr) -> bool {
    let text = target.to_string_lossy();
    ["https://", "http://", "ssh://", "git://", "git+ssh://"]
        .iter()
        .any(|prefix| text.starts_with(prefix))
        || {
            let bytes = target.as_encoded_bytes();
            let Some(colon) = bytes.iter().position(|byte| *byte == b':') else {
                return false;
            };
            let slash = bytes.iter().position(|byte| *byte == b'/');
            colon > 0 && slash.is_none_or(|slash| colon < slash) && !bytes[..colon].contains(&b'\\')
        }
}

fn is_external_remote_helper(target: &OsStr) -> bool {
    let bytes = target.as_encoded_bytes();
    // Git's ext:: and <transport>:: syntax launches an external helper.
    bytes.windows(2).any(|window| window == b"::")
        || bytes.starts_with(b"ext:")
        || bytes.starts_with(b"!/")
}

pub(super) fn classify_submodule(args: &[OsString]) -> Classification {
    let parsed = parse_args(
        args,
        &["branch", "reference", "depth", "jobs", "filter"],
        &['b'],
    );
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("status" | "summary") => Classification::allow("submodule inspection"),
        _ => Classification::guard("submodule mutation or unclassified operation"),
    }
}

pub(super) fn classify_config(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["file", "blob", "type", "default"], &['f']);
    // Mutations and editor-based operations must win over --global/--system:
    // those flags select a config scope, they do not make a write read-only.
    if parsed.has_long("unset")
        || parsed.has_long("unset-all")
        || parsed.has_long("add")
        || parsed.has_long("replace-all")
        || parsed.has_long("rename-section")
        || parsed.has_long("remove-section")
        || parsed.has_long("edit")
        || parsed.has_short('e')
        || parsed.positional_count() >= 2
        || is_config_write_subcommand(parsed.first_positional())
    {
        return Classification::guard("config write or editor invocation");
    }
    Classification::allow("config read")
}

pub(super) fn classify_init(args: &[OsString], prefix: &[OsString]) -> Classification {
    let parsed = parse_args(
        args,
        &[
            "separate-git-dir",
            "shared",
            "template",
            "initial-branch",
            "object-format",
            "ref-format",
        ],
        &[],
    );
    let global_metadata_redirect = prefix.iter().any(|arg| {
        let bytes = arg.as_encoded_bytes();
        bytes == b"--bare"
            || bytes == b"--git-dir"
            || bytes == b"--work-tree"
            || bytes.starts_with(b"--git-dir=")
            || bytes.starts_with(b"--work-tree=")
    });
    if global_metadata_redirect
        || parsed.has_long("bare")
        || parsed.has_long("separate-git-dir")
        || parsed.has_long("shared")
        || parsed.has_long("template")
        || parsed.has_long("object-format")
        || parsed.has_long("ref-format")
    {
        Classification::guard("git init metadata or filesystem redirection")
    } else {
        // An ordinary init is allowed only when run.rs proves it is outside
        // every existing repository. A nested init changes the protected tree.
        Classification::guard("git init may create nested repository metadata")
    }
}

pub(super) fn classify_grep(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["open-files-in-pager"], &[]);
    if parsed.has_short('O') || parsed.has_long("open-files-in-pager") {
        Classification::guard("grep external pager command")
    } else if parsed.has_long("output") {
        Classification::guard("grep output file")
    } else {
        Classification::allow("grep inspection")
    }
}

pub(super) fn classify_ls_remote(args: &[OsString], config: &GitConfig) -> Classification {
    let parsed = parse_args(args, &["upload-pack"], &[]);
    let custom_transport = parsed
        .first_positional()
        .map(|remote| config.rewrite_url(remote))
        .is_some_and(|remote| is_external_remote_helper(&remote));
    if parsed.has_long("upload-pack") {
        Classification::guard("custom ls-remote upload-pack command")
    } else if custom_transport {
        Classification::guard("custom ls-remote transport helper")
    } else {
        Classification::allow("ls-remote inspection")
    }
}

/// Classify `git clone`. A clone writes a new repository and never overwrites
/// files, since Git refuses a non-empty destination, so a plain clone is
/// allowed. These options run a program or redirect repository metadata, so
/// they are guarded: `--upload-pack`, `--template` (its hooks run during the
/// clone), `--config`, `--recurse-submodules` (and `--also-filter-submodules`),
/// `--separate-git-dir` and `--bundle-uri`. A source URL that names an external
/// transport helper is guarded too.
pub(super) fn classify_clone(args: &[OsString], config: &GitConfig) -> Classification {
    let parsed = parse_args(
        args,
        &[
            "upload-pack",
            "template",
            "config",
            "separate-git-dir",
            "reference",
            "reference-if-able",
            "origin",
            "branch",
            "depth",
            "shallow-since",
            "shallow-exclude",
            "jobs",
            "filter",
            "server-option",
            "bundle-uri",
            "revision",
            "ref-format",
            "object-format",
        ],
        &['u', 'c', 'o', 'b', 'j'],
    );
    let custom_transport = parsed
        .first_positional()
        .map(|source| config.rewrite_url(source))
        .is_some_and(|source| is_external_remote_helper(&source));
    if parsed.has_short('u') || parsed.has_long("upload-pack") {
        Classification::guard("custom clone upload-pack command")
    } else if parsed.has_long("template") {
        Classification::guard("clone template may install hooks that run during the clone")
    } else if parsed.has_short('c') || parsed.has_long("config") {
        Classification::guard("clone configuration may enable external programs")
    } else if parsed.has_long("recurse-submodules")
        || parsed.has_long("recursive")
        || parsed.has_long("also-filter-submodules")
    {
        Classification::guard("recursive submodule clone cannot be resolved safely")
    } else if parsed.has_long("separate-git-dir") {
        Classification::guard("clone metadata redirection")
    } else if parsed.has_long("bundle-uri") {
        Classification::guard("clone bundle URI transport")
    } else if custom_transport {
        Classification::guard("custom clone transport helper")
    } else {
        Classification::allow("clone")
    }
}

/// Git 2.46 added `git config <subcommand>`. A key always contains a dot, so a
/// bare first word is a subcommand, and these write configuration.
fn is_config_write_subcommand(first: Option<&OsStr>) -> bool {
    matches!(
        first.and_then(OsStr::to_str),
        Some("set" | "unset" | "edit" | "rename-section" | "remove-section")
    )
}

pub(super) fn classify_output_option(args: &[OsString], reason: &'static str) -> Classification {
    let parsed = parse_args(args, &["format", "pretty"], &[]);
    let signature_format = parsed
        .long_values("format")
        .chain(parsed.long_values("pretty"))
        .flatten()
        .any(|value| value.to_string_lossy().contains("%G"));
    if parsed.has_long("output") {
        Classification::guard(reason)
    } else if parsed.has_long("show-signature") || signature_format {
        Classification::guard("signature verification may execute an external program")
    } else {
        Classification::allow("read-only Git command")
    }
}

pub(super) fn classify_archive(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["remote"], &['o']);
    if parsed.has_long("remote") {
        Classification::guard("remote archive transport")
    } else if parsed.has_short('o') || parsed.has_long("output") {
        Classification::guard("archive output file")
    } else {
        Classification::allow("archive")
    }
}

pub(super) fn classify_bundle(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &[], &[]);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("verify" | "list-heads") => Classification::allow("bundle inspection"),
        Some("create" | "unbundle") => Classification::guard("bundle write"),
        _ => Classification::guard("bundle"),
    }
}

pub(super) fn classify_format_patch(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["output-directory"], &['o']);
    if parsed.has_long("output-directory") || parsed.has_short('o') {
        Classification::guard("format-patch output directory")
    } else if parsed.has_long("stdout") && !parsed.has_negated_long("stdout") {
        Classification::allow("format-patch stdout")
    } else {
        Classification::guard("format-patch writes files")
    }
}

#[cfg(test)]
mod local_repository_tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn signed_commit_and_tag_are_guarded() {
        assert_eq!(
            classify_commit(&[OsString::from("-S")]).decision,
            crate::guard::classify::Decision::Guard
        );
        assert_eq!(
            classify_tag(&[OsString::from("--sign")]).decision,
            crate::guard::classify::Decision::Guard
        );
    }

    #[test]
    fn file_urls_only_accept_local_authorities() {
        let cwd = Path::new("/tmp/current");
        assert_eq!(
            local_push_path(OsStr::new("file:///tmp/remote.git"), cwd),
            Some(PathBuf::from("/tmp/remote.git"))
        );
        assert_eq!(
            local_push_path(OsStr::new("file://localhost/tmp/remote.git"), cwd),
            Some(PathBuf::from("/tmp/remote.git"))
        );
        assert_eq!(
            local_push_path(OsStr::new("file://remote-host/tmp/remote.git"), cwd),
            None
        );
    }

    #[test]
    fn worktree_add_and_signature_verification_are_guarded() {
        assert_eq!(
            classify_worktree(&[
                OsString::from("add"),
                OsString::from("--detach"),
                OsString::from("../wt")
            ])
            .decision,
            crate::guard::classify::Decision::Guard
        );
        assert_eq!(
            classify_output_option(&[OsString::from("--show-signature")], "output file option")
                .decision,
            crate::guard::classify::Decision::Guard
        );
    }

    #[test]
    fn resolves_direct_linked_worktree_gitdir_to_shared_common_directory() {
        let temp = tempdir().expect("tempdir");
        let common = temp.path().join("main.git");
        let worktree_git = common.join("worktrees/linked");
        let worktree = temp.path().join("linked");
        fs::create_dir_all(&worktree_git).expect("create worktree gitdir");
        fs::create_dir_all(&worktree).expect("create worktree");
        fs::write(worktree_git.join("commondir"), "../..\n").expect("write commondir");
        fs::write(
            worktree_git.join("gitdir"),
            worktree.join(".git").display().to_string(),
        )
        .expect("write gitdir backlink");
        fs::write(worktree_git.join("HEAD"), "ref: refs/heads/main\n")
            .expect("write worktree HEAD");

        assert_eq!(
            local_repository_common_dir(&worktree_git).expect("resolve direct worktree gitdir"),
            Some(fs::canonicalize(&common).expect("canonical common dir"))
        );
    }

    #[test]
    fn resolves_linked_worktree_to_shared_common_git_directory() {
        let temp = tempdir().expect("tempdir");
        let common = temp.path().join("main.git");
        let worktree_git = common.join("worktrees/linked");
        let worktree = temp.path().join("linked");
        fs::create_dir_all(&worktree_git).expect("create worktree gitdir");
        fs::create_dir_all(&worktree).expect("create worktree");
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", worktree_git.display()),
        )
        .expect("write gitfile");
        fs::write(worktree_git.join("commondir"), "../..\n").expect("write commondir");

        assert_eq!(
            local_repository_common_dir(&worktree).expect("resolve common dir"),
            Some(fs::canonicalize(&common).expect("canonical common dir"))
        );
    }
}
