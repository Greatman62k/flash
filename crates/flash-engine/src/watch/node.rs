//! The editable copy of a stored tree that an incremental save rewrites.
//!
//! Only directories that a change passes through are read from the vault.
//! Every other directory stays a [`Node::Stored`] reference and is written
//! back by id, so a one-file edit costs time in proportion to the depth of
//! that file, not to the number of directories in the workspace.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use crate::error::{Error, Result};
use crate::types::ObjectId;
use crate::vault::{EntryKind, ObjectKind, Tree, TreeEntry, Vault};
use crate::workspace::ScannedEntry;

type Children = BTreeMap<Vec<u8>, Node>;

enum Node {
    /// A directory whose entries are in memory.
    Directory { children: Children, mode: u32 },
    /// A directory still in the vault, unchanged since the previous save.
    Stored { id: ObjectId, mode: u32 },
    Leaf {
        kind: EntryKind,
        mode: u32,
        id: ObjectId,
    },
}

/// A previous root tree opened for editing.
pub(super) struct TreeEdit<'v> {
    vault: &'v Vault,
    root: Node,
}

impl<'v> TreeEdit<'v> {
    pub(super) fn load(vault: &'v Vault, root_id: ObjectId) -> Result<Self> {
        Ok(Self {
            vault,
            root: load_directory(vault, root_id, 0o755)?,
        })
    }

    /// Remove the node at `path`, whatever it is. A missing path is ignored.
    pub(super) fn remove_path(&mut self, path: &Path) -> Result<()> {
        let components = path_components(path);
        let Some((last, ancestors)) = components.split_last() else {
            return Ok(());
        };
        if let Some(children) = parent_children(self.vault, &mut self.root, ancestors)? {
            children.remove(last);
        }
        Ok(())
    }

    /// Remove `path` only when it is a file or symlink node; directories stay.
    pub(super) fn remove_leaf(&mut self, path: &Path) -> Result<()> {
        let components = path_components(path);
        let Some((last, ancestors)) = components.split_last() else {
            return Ok(());
        };
        if let Some(children) = parent_children(self.vault, &mut self.root, ancestors)?
            && matches!(children.get(last), Some(Node::Leaf { .. }))
        {
            children.remove(last);
        }
        Ok(())
    }

    pub(super) fn insert_entry(&mut self, entry: &ScannedEntry, id: ObjectId) -> Result<()> {
        let components = path_components(entry.relative_path());
        insert_node(
            self.vault,
            &mut self.root,
            &components,
            (entry.kind(), entry.mode(), id),
            entry.relative_path(),
        )
    }

    /// Store the edited tree and return its root id.
    pub(super) fn write(&self) -> Result<ObjectId> {
        write_tree(self.vault, &self.root)
    }
}

#[cfg(test)]
thread_local! {
    static TREE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static TREE_WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Forget the directory read and write counts of this thread.
#[cfg(test)]
pub(super) fn reset_io_counts() {
    TREE_READS.with(|count| count.set(0));
    TREE_WRITES.with(|count| count.set(0));
}

/// Directories read from and written to the vault by this thread since the
/// last reset.
#[cfg(test)]
pub(super) fn io_counts() -> (usize, usize) {
    (
        TREE_READS.with(std::cell::Cell::get),
        TREE_WRITES.with(std::cell::Cell::get),
    )
}

/// Read one directory. Its subdirectories stay stored until a change needs them.
fn load_directory(vault: &Vault, tree_id: ObjectId, mode: u32) -> Result<Node> {
    #[cfg(test)]
    TREE_READS.with(|count| count.set(count.get() + 1));
    let bytes = vault.read_object(ObjectKind::Tree, tree_id)?;
    let tree = Tree::decode(&bytes)?;
    let mut children = BTreeMap::new();
    for entry in tree.entries() {
        let node = match entry.kind() {
            EntryKind::Directory => Node::Stored {
                id: entry.id(),
                mode: entry.mode(),
            },
            kind => Node::Leaf {
                kind,
                mode: entry.mode(),
                id: entry.id(),
            },
        };
        children.insert(entry.name().to_vec(), node);
    }
    Ok(Node::Directory { children, mode })
}

/// The entries of a directory node, reading it from the vault first when it is
/// still stored. `None` when the node is a file or symlink.
fn children_of<'a>(vault: &Vault, node: &'a mut Node) -> Result<Option<&'a mut Children>> {
    let stored = match node {
        Node::Stored { id, mode } => Some((*id, *mode)),
        _ => None,
    };
    if let Some((id, mode)) = stored {
        *node = load_directory(vault, id, mode)?;
    }
    Ok(match node {
        Node::Directory { children, .. } => Some(children),
        _ => None,
    })
}

/// The entries of the directory reached through `ancestors`, or `None` when
/// the path leaves the tree or runs into a file.
fn parent_children<'a>(
    vault: &Vault,
    root: &'a mut Node,
    ancestors: &[Vec<u8>],
) -> Result<Option<&'a mut Children>> {
    let mut node = root;
    for name in ancestors {
        let Some(children) = children_of(vault, node)? else {
            return Ok(None);
        };
        let Some(child) = children.get_mut(name) else {
            return Ok(None);
        };
        node = child;
    }
    children_of(vault, node)
}

fn insert_node(
    vault: &Vault,
    node: &mut Node,
    components: &[Vec<u8>],
    (kind, mode, id): (EntryKind, u32, ObjectId),
    path: &Path,
) -> Result<()> {
    let Some((first, rest)) = components.split_first() else {
        return Ok(());
    };
    let collides = || Error::InvalidWorkspace {
        path: path.to_path_buf(),
        reason: "path collides with a file",
    };
    let Some(children) = children_of(vault, node)? else {
        return Err(collides());
    };
    if !rest.is_empty() {
        let child = children
            .entry(first.clone())
            .or_insert_with(|| Node::Directory {
                children: BTreeMap::new(),
                mode: 0o755,
            });
        return insert_node(vault, child, rest, (kind, mode, id), path);
    }
    if kind == EntryKind::Directory {
        return match children.get_mut(first) {
            Some(Node::Directory { mode: existing, .. } | Node::Stored { mode: existing, .. }) => {
                *existing = mode;
                Ok(())
            }
            Some(Node::Leaf { .. }) => Err(collides()),
            None => {
                children.insert(
                    first.clone(),
                    Node::Directory {
                        children: BTreeMap::new(),
                        mode,
                    },
                );
                Ok(())
            }
        };
    }
    if children.contains_key(first) {
        return Err(Error::InvalidWorkspace {
            path: path.to_path_buf(),
            reason: "duplicate workspace path",
        });
    }
    children.insert(first.clone(), Node::Leaf { kind, mode, id });
    Ok(())
}

fn write_tree(vault: &Vault, node: &Node) -> Result<ObjectId> {
    let Node::Directory { children, .. } = node else {
        return Err(Error::InvalidWorkspace {
            path: PathBuf::from("."),
            reason: "root is not a directory",
        });
    };
    let mut entries = Vec::with_capacity(children.len());
    for (name, child) in children {
        let entry = match child {
            Node::Directory { mode, .. } => {
                let id = write_tree(vault, child)?;
                TreeEntry::with_mode(name.clone(), EntryKind::Directory, *mode, id)
            }
            Node::Stored { id, mode } => {
                // Cheap: one stat per sibling of a loaded directory, and a
                // rehash only when the object's fingerprint is not known good.
                vault.verify_object_cached(ObjectKind::Tree, *id)?;
                TreeEntry::with_mode(name.clone(), EntryKind::Directory, *mode, *id)
            }
            Node::Leaf { kind, mode, id } => TreeEntry::with_mode(name.clone(), *kind, *mode, *id),
        };
        entries.push(entry);
    }
    #[cfg(test)]
    TREE_WRITES.with(|count| count.set(count.get() + 1));
    vault.put_tree(&Tree::new(entries)?)
}

fn path_components(path: &Path) -> Vec<Vec<u8>> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(path_bytes(name)),
            _ => None,
        })
        .collect()
}

#[cfg(unix)]
fn path_bytes(value: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    value.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_bytes(value: &std::ffi::OsStr) -> Vec<u8> {
    value.to_string_lossy().as_bytes().to_vec()
}
