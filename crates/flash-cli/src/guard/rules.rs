use std::ffi::{OsStr, OsString};

use super::classify::Classification;
use super::options::parse_args;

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

pub(super) fn classify_remote(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &[], &['v']);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("remove" | "rm" | "prune") => Classification::guard("remote remove or prune"),
        _ => Classification::allow("remote"),
    }
}

pub(super) fn classify_fetch(args: &[OsString]) -> Classification {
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
    let forced_refspec = (0..parsed.positional_count())
        .filter_map(|index| parsed.positional(index))
        .any(|arg| arg.as_encoded_bytes().starts_with(b"+"));
    if parsed.has_short('f')
        || parsed.has_short('p')
        || parsed.has_short('P')
        || parsed.has_long("force")
        || parsed.has_long("prune")
        || parsed.has_long("prune-tags")
        || forced_refspec
    {
        Classification::guard("fetch prune or force")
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
        Some("remove" | "prune") => Classification::guard("notes remove or prune"),
        _ => Classification::allow("notes"),
    }
}
