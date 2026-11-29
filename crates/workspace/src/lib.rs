//! The workspace model: where the code lives and how far it is loaded.
//!
//! A workspace is a list of roots. Each root is a directory the client asked
//! the server to analyze, plus a state that tells features how much of it is
//! available:
//!
//! ```text
//! Loading -> Ready -> Degraded -> Ready
//!    |         ^         |
//!    +-> Failed ---------+
//! ```
//!
//! The workspace never opens a source file: the server reads bytes into the
//! VFS and owns IO policy. [`project`] maps roots and manifests to
//! [`project::ProjectSources`], the editor-neutral description the analysis
//! installs. Package instances by cfg and overlay-aware manifests are the
//! remaining project work and attach here without changing [`Workspace`].
//!
//! Every lookup is by [`VfsPath`] and every containment check is on a path
//! component boundary, so `/a/bc` never resolves into the root `/a/b`.

#![warn(missing_docs)]

pub mod project;

use std::fmt;

use seal_vfs::VfsPath;

/// The identity of a workspace root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RootId(u32);

impl RootId {
    /// Returns the dense zero-based index of this root.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

impl fmt::Display for RootId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// How much of a root is available to features.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootState {
    /// Discovery and model construction are in progress. Features return
    /// partial results.
    Loading,
    /// The model is registered and features run normally.
    Ready,
    /// The root is usable but its configuration is broken. The last good model
    /// is kept; the message is reported on the manifest.
    Degraded {
        /// A stable, user-facing description of the problem.
        message: String,
    },
    /// The root cannot be loaded at all. Files opened from it still work in
    /// loose mode.
    Failed {
        /// A stable, user-facing description of the problem.
        message: String,
    },
}

impl RootState {
    /// Returns `true` when the root can serve features on its model.
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready | Self::Degraded { .. })
    }
}

/// One workspace root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    /// The stable identity of the root.
    pub id: RootId,
    /// The normalized absolute directory.
    pub path: VfsPath,
    /// How far the root is loaded.
    pub state: RootState,
}

/// The set of roots the server analyzes.
#[derive(Clone, Debug, Default)]
pub struct Workspace {
    roots: Vec<Root>,
    next_id: u32,
}

impl Workspace {
    /// Creates an empty workspace.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a root, or returns the existing id when the path is already a root.
    pub fn add_root(&mut self, path: VfsPath) -> RootId {
        if let Some(root) = self.roots.iter().find(|root| root.path == path) {
            return root.id;
        }
        let id = RootId(self.next_id);
        self.next_id += 1;
        self.roots.push(Root {
            id,
            path,
            state: RootState::Loading,
        });
        self.roots.sort_by(|left, right| left.path.cmp(&right.path));
        id
    }

    /// Removes a root. Returns `false` when the id is unknown.
    pub fn remove_root(&mut self, id: RootId) -> bool {
        let before = self.roots.len();
        self.roots.retain(|root| root.id != id);
        self.roots.len() != before
    }

    /// Replaces the state of a root. Returns `false` when the id is unknown.
    pub fn set_state(&mut self, id: RootId, state: RootState) -> bool {
        match self.root_mut(id) {
            Some(root) => {
                root.state = state;
                true
            }
            None => false,
        }
    }

    /// Returns a root by id.
    pub fn root(&self, id: RootId) -> Option<&Root> {
        self.roots.iter().find(|root| root.id == id)
    }

    /// Returns the root that contains `path`, choosing the deepest one.
    ///
    /// A path outside every root is a loose file: it is analyzed but not
    /// indexed.
    pub fn root_for_path(&self, path: &VfsPath) -> Option<&Root> {
        self.roots
            .iter()
            .filter(|root| path.is_within(&root.path))
            .max_by_key(|root| root.path.as_str().len())
    }

    /// Returns `true` when `path` belongs to some root.
    pub fn contains(&self, path: &VfsPath) -> bool {
        self.root_for_path(path).is_some()
    }

    /// Returns every root, sorted by path.
    pub fn roots(&self) -> &[Root] {
        &self.roots
    }

    /// Returns the number of roots.
    pub fn len(&self) -> usize {
        self.roots.len()
    }

    /// Returns `true` when there are no roots.
    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    fn root_mut(&mut self, id: RootId) -> Option<&mut Root> {
        self.roots.iter_mut().find(|root| root.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::{RootState, Workspace};
    use seal_vfs::VfsPath;

    fn path(value: &str) -> VfsPath {
        VfsPath::parse(value).expect("path parses")
    }

    #[test]
    fn adding_a_root_twice_reuses_its_identity() {
        let mut workspace = Workspace::new();
        let first = workspace.add_root(path("/ws"));
        let second = workspace.add_root(path("/ws"));
        assert_eq!(first, second);
        assert_eq!(workspace.len(), 1);
        assert_eq!(workspace.roots()[0].state, RootState::Loading);
    }

    #[test]
    fn containment_picks_the_deepest_root() {
        let mut workspace = Workspace::new();
        let outer = workspace.add_root(path("/ws"));
        let inner = workspace.add_root(path("/ws/vendor/lib"));
        assert_eq!(
            workspace
                .root_for_path(&path("/ws/vendor/lib/src/a.sl"))
                .map(|root| root.id),
            Some(inner)
        );
        assert_eq!(
            workspace
                .root_for_path(&path("/ws/src/a.sl"))
                .map(|root| root.id),
            Some(outer)
        );
        assert!(workspace.root_for_path(&path("/elsewhere/a.sl")).is_none());
    }

    #[test]
    fn containment_respects_component_boundaries() {
        let mut workspace = Workspace::new();
        workspace.add_root(path("/ws/a"));
        assert!(!workspace.contains(&path("/ws/ab/c.sl")));
        assert!(workspace.contains(&path("/ws/a/c.sl")));
    }

    #[test]
    fn roots_can_be_removed_and_states_replaced() {
        let mut workspace = Workspace::new();
        let id = workspace.add_root(path("/ws"));
        assert!(workspace.set_state(
            id,
            RootState::Degraded {
                message: "broken manifest".to_owned()
            }
        ));
        assert!(workspace.root(id).expect("root").state.is_ready());
        assert!(workspace.remove_root(id));
        assert!(!workspace.remove_root(id));
        assert!(!workspace.set_state(
            id,
            RootState::Failed {
                message: "gone".to_owned()
            }
        ));
        assert!(workspace.is_empty());
    }
}
