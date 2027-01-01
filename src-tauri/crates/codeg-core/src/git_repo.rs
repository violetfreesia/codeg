//! Single source of truth for "is this path a git repository?" detection.
//!
//! The check is deliberately strict: the exact path must contain a `.git`
//! entry (directory for regular repos, file for linked worktrees and
//! submodules). We do **not** walk up to ancestors.
//!
//! Rationale: codeg scopes every workspace-facing feature (file tree
//! watcher, git changes panel, log panel) to the directory the user opens.
//! If one code path walks up and another doesn't, the UI falls into a
//! "schizophrenic" state where some panels see a repo and others don't.
//! Keeping the primitive strict forces every consumer onto the same
//! interpretation.
//!
//! Bare repositories are intentionally not supported — they have no working
//! tree, which makes them an unusual target for a workspace-oriented editor.

use std::{
    collections::HashSet,
    ffi::OsStr,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::app_error::AppCommandError;

/// Maximum number of direct child git repositories discovered under a non-repo
/// parent directory.
pub const MAX_NESTED_GIT_REPOS: usize = 64;

const NESTED_REPO_SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "vendor",
    "__pycache__",
];

/// Disk-level descriptor for a direct child git repository discovered under a
/// non-repo parent workspace directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NestedGitRepo {
    /// Directory name relative to the workspace root (single segment).
    pub rel_path: String,
    /// User-facing absolute path rooted under the opened workspace display path.
    pub abs_path: String,
    /// Display name for the repository (same as `rel_path` at depth 1).
    pub name: String,
    /// True when the child repo is a linked git worktree.
    pub is_worktree: bool,
}

/// Discovered child git repository enriched with its current `HEAD` state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceNestedRepo {
    pub rel_path: String,
    pub abs_path: String,
    pub name: String,
    pub branch: Option<String>,
    pub detached: bool,
    pub short_sha: Option<String>,
    pub is_worktree: bool,
}

/// Returns true when `path` is the root of a git working tree.
///
/// `.git` may be a directory (normal repo) or a file (worktree/submodule
/// pointer). `Path::exists` treats both as present.
pub fn is_git_repo(path: &Path) -> bool {
    path.join(".git").exists()
}

/// Discover direct child directories (depth 1) that are themselves git working
/// trees when `root_canonical` is **not** a git repository.
///
/// - Returns empty immediately when `root_canonical` is already a git repo so
///   single-repo workspaces preserve their exact existing behavior.
/// - Skips hidden entries (`.git-backup-*`, `.venv`, etc.) and common build /
///   dependency directories (`node_modules`, `target`, `dist`, …).
/// - Follows symlinked directories safely, deduplicating by canonical target
///   and ignoring links that point back to `root_canonical`.
/// - Builds `abs_path` under `root_display` so user-facing paths match the
///   opened folder prefix even when `root_display` traverses a symlink.
pub fn discover_direct_child_git_repos(
    root_display: &Path,
    root_canonical: &Path,
) -> Vec<NestedGitRepo> {
    if is_git_repo(root_canonical) {
        return Vec::new();
    }

    let Ok(entries) = fs::read_dir(root_canonical) else {
        return Vec::new();
    };

    // Sort candidates before canonical-target deduplication, prioritizing real
    // directories over symlinks so a real child repo always wins deterministically
    // if a sibling symlink points to the same target.
    let mut raw_entries: Vec<(bool, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if name.is_empty()
            || name.starts_with('.')
            || NESTED_REPO_SKIP_DIRS.contains(&name.as_ref())
        {
            continue;
        }
        let entry_path = entry.path();
        let is_symlink = fs::symlink_metadata(&entry_path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        raw_entries.push((is_symlink, name.into_owned(), entry_path));
    }
    raw_entries.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
            .then_with(|| a.1.cmp(&b.1))
    });

    let mut seen_targets = HashSet::new();
    seen_targets.insert(root_canonical.to_path_buf());

    let mut repos = Vec::new();
    for (_is_symlink, rel_path, entry_path) in raw_entries {
        let Ok(meta) = fs::metadata(&entry_path) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }

        let Ok(target_canonical) = fs::canonicalize(&entry_path) else {
            continue;
        };
        if !seen_targets.insert(target_canonical.clone()) {
            continue;
        }

        if !is_git_repo(&target_canonical) {
            continue;
        }

        let abs_path = crate::paths::simplify_verbatim_path(&root_display.join(&rel_path))
            .to_string_lossy()
            .into_owned();
        let is_worktree = main_worktree_root(&target_canonical).is_some();

        repos.push(NestedGitRepo {
            name: rel_path.clone(),
            rel_path,
            abs_path,
            is_worktree,
        });
    }

    repos.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.name.cmp(&b.name))
    });
    repos.truncate(MAX_NESTED_GIT_REPOS);
    repos
}

/// Validate an optional `repo_path` against an authorized workspace `folder_root`.
///
/// - Returns `Ok(None)` when `requested_repo_path` is absent/blank or resolves
///   to `folder_root` itself (so single-repo callers keep their canonical
///   no-override behavior).
/// - Returns `Ok(Some(abs_path))` when it matches one of `folder_root`'s
///   discovered direct child git repositories.
/// - Rejects any path outside the workspace or not a direct child git repo.
pub fn validate_workspace_repo_path(
    folder_root: &Path,
    requested_repo_path: Option<&str>,
) -> Result<Option<String>, AppCommandError> {
    let Some(raw) = requested_repo_path
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };

    let root_canonical = fs::canonicalize(folder_root).map_err(|err| {
        AppCommandError::not_found("Workspace path does not exist").with_detail(err.to_string())
    })?;
    let target_canonical = fs::canonicalize(Path::new(raw)).map_err(|err| {
        AppCommandError::permission_denied("Repository path is not accessible")
            .with_detail(err.to_string())
    })?;

    if target_canonical == root_canonical {
        return Ok(None);
    }

    let discovered = discover_direct_child_git_repos(folder_root, &root_canonical);
    for repo in discovered {
        if let Ok(candidate_canonical) = fs::canonicalize(Path::new(&repo.abs_path)) {
            if candidate_canonical == target_canonical {
                return Ok(Some(repo.abs_path));
            }
        }
    }

    Err(AppCommandError::permission_denied(
        "Repository path must belong to the workspace folder or one of its direct child Git repositories",
    ))
}

/// The main working tree `path` belongs to, when `path` is a **linked git
/// worktree** (`git worktree add`). `None` for a normal repo, a submodule or
/// other plain gitlink, a worktree of a bare repo, and anything unreadable.
///
/// This reads git's own on-disk pointers rather than spawning `git`, the same
/// way the workspace watcher resolves a worktree's metadata dirs: `<path>/.git`
/// is a FILE holding `gitdir: <private>`, and the private dir carries a
/// `commondir` file pointing at the repository's shared git dir. `commondir` is
/// the linked-worktree signature (a submodule's git dir has none), and for a
/// non-bare repo that shared dir is `<main working tree>/.git`, so its parent is
/// the answer.
///
/// The result is de-verbatimed ([`crate::paths::simplify_verbatim_path`]): it is
/// compared against, and stored as, ordinary user-facing paths, never fed back
/// into a jail check.
pub fn main_worktree_root(path: &Path) -> Option<PathBuf> {
    let dot_git = path.join(".git");
    // A normal repo keeps a `.git` DIRECTORY; only a link has a file.
    if !fs::symlink_metadata(&dot_git).ok()?.file_type().is_file() {
        return None;
    }
    let pointer = fs::read_to_string(&dot_git).ok()?;
    let gitdir = pointer
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|value| !value.is_empty())?;

    let private = PathBuf::from(gitdir);
    let private = if private.is_absolute() {
        private
    } else {
        path.join(private)
    };
    let private = fs::canonicalize(&private).ok()?;

    let commondir = fs::read_to_string(private.join("commondir")).ok()?;
    let commondir = commondir.trim();
    if commondir.is_empty() {
        return None;
    }
    let common = PathBuf::from(commondir);
    let common = if common.is_absolute() {
        common
    } else {
        private.join(common)
    };
    let common = fs::canonicalize(&common).ok()?;

    // Only a non-bare repo keeps its shared git dir at `<root>/.git`. A bare
    // repo's is the repository directory itself, and it has no working tree to
    // group under.
    if common.file_name()? != OsStr::new(".git") {
        return None;
    }
    Some(crate::paths::simplify_verbatim_path(common.parent()?))
}

/// Preflight guard for git commands. Short-circuits with a typed error code
/// when the target path is not a git working tree, so callers avoid locale-
/// dependent stderr parsing for the most common "wrong folder" failure.
pub fn ensure_git_repo(path: &str) -> Result<(), AppCommandError> {
    let root = Path::new(path);

    let root_meta = fs::metadata(root).map_err(|err| match err.kind() {
        ErrorKind::NotFound => {
            AppCommandError::not_found(format!("Workspace path does not exist: {path}"))
        }
        ErrorKind::PermissionDenied => {
            AppCommandError::permission_denied(format!("Cannot access workspace path: {path}"))
                .with_detail(err.to_string())
        }
        _ => AppCommandError::io(err)
            .with_detail(format!("Failed to inspect workspace path: {path}")),
    })?;

    if !root_meta.is_dir() {
        return Err(AppCommandError::invalid_input(format!(
            "Workspace path is not a directory: {path}"
        )));
    }

    let git_path = root.join(".git");
    match fs::metadata(&git_path) {
        Ok(_) => Ok(()),
        Err(err) => match err.kind() {
            ErrorKind::NotFound => Err(AppCommandError::not_a_git_repository(format!(
                "Not a Git repository: {path}"
            ))),
            ErrorKind::PermissionDenied => Err(AppCommandError::permission_denied(format!(
                "Cannot access Git metadata: {}",
                git_path.display()
            ))
            .with_detail(err.to_string())),
            _ => Err(AppCommandError::io(err).with_detail(format!(
                "Failed to inspect Git metadata: {}",
                git_path.display()
            ))),
        },
    }
}

/// Build a fake linked-worktree layout under `root`, returning
/// `(main_working_tree, linked_worktree)`. Mirrors what real git writes:
/// `<wt>/.git` is a FILE pointing at a private dir under
/// `<main>/.git/worktrees/`, which carries a `commondir` file pointing back at
/// the shared `.git`. Shared with the import tests, which need the same layout
/// on disk to exercise the folder-parent decision, and (through `test-utils`)
/// with the root package's conversation tests.
#[cfg(any(test, feature = "test-utils"))]
pub fn fixture_linked_worktree(root: &Path) -> (PathBuf, PathBuf) {
    let main = root.join("main");
    let common = main.join(".git");
    fs::create_dir_all(common.join("refs/heads")).expect("common refs");
    let private = common.join("worktrees/wt");
    fs::create_dir_all(&private).expect("private dir");
    // `../..` from `<common>/worktrees/wt` resolves back to `<common>`.
    fs::write(private.join("commondir"), "../..\n").expect("commondir");

    let worktree = root.join("wt");
    fs::create_dir_all(&worktree).expect("worktree dir");
    let private_canon = fs::canonicalize(&private).expect("canon private");
    fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", private_canon.display()),
    )
    .expect("gitdir pointer");

    (
        crate::paths::simplify_verbatim_path(&fs::canonicalize(&main).expect("canon main")),
        crate::paths::simplify_verbatim_path(&fs::canonicalize(&worktree).expect("canon worktree")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_worktree_root_resolves_a_linked_worktree() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize root");
        let (main, worktree) = fixture_linked_worktree(&root);

        assert_eq!(main_worktree_root(&worktree), Some(main));
    }

    #[test]
    fn main_worktree_root_is_none_for_a_normal_repo() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize root");
        std::fs::create_dir_all(root.join(".git")).expect("create .git dir");

        assert_eq!(main_worktree_root(&root), None);
    }

    #[test]
    fn main_worktree_root_is_none_without_a_repo() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize root");

        assert_eq!(main_worktree_root(&root), None);
    }

    /// A submodule's `.git` file points at a FULL repository (its own
    /// `objects/`) with no `commondir` marker. It is not a worktree of the
    /// superproject and must not be grouped under it.
    #[test]
    fn main_worktree_root_is_none_for_a_submodule() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize root");

        let module_git = root.join("super/.git/modules/sub");
        std::fs::create_dir_all(module_git.join("objects")).expect("module objects");
        let module_git = std::fs::canonicalize(&module_git).expect("canon module git");

        let submodule = root.join("sub");
        std::fs::create_dir_all(&submodule).expect("submodule dir");
        std::fs::write(
            submodule.join(".git"),
            format!("gitdir: {}\n", module_git.display()),
        )
        .expect("gitdir pointer");

        assert_eq!(main_worktree_root(&submodule), None);
    }

    /// A worktree of a BARE repo: `commondir` names the repository directory
    /// itself, so there is no main working tree to group under.
    #[test]
    fn main_worktree_root_is_none_for_a_bare_repo_worktree() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize root");

        let common = root.join("repo.git");
        std::fs::create_dir_all(common.join("refs/heads")).expect("common refs");
        let private = common.join("worktrees/wt");
        std::fs::create_dir_all(&private).expect("private dir");
        std::fs::write(private.join("commondir"), "../..\n").expect("commondir");

        let worktree = root.join("wt");
        std::fs::create_dir_all(&worktree).expect("worktree dir");
        let private_canon = std::fs::canonicalize(&private).expect("canon private");
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", private_canon.display()),
        )
        .expect("gitdir pointer");

        assert_eq!(main_worktree_root(&worktree), None);
    }

    /// git writes an absolute `gitdir:`, but a hand-written relative one is
    /// legal and resolves against the worktree directory.
    #[test]
    fn main_worktree_root_accepts_a_relative_gitdir_pointer() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize root");
        let (main, worktree) = fixture_linked_worktree(&root);
        std::fs::write(worktree.join(".git"), "gitdir: ../main/.git/worktrees/wt\n")
            .expect("relative gitdir pointer");

        assert_eq!(main_worktree_root(&worktree), Some(main));
    }

    #[test]
    fn discover_direct_child_git_repos_finds_depth_one_repos_and_skips_hidden_and_ignored() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize root");

        // Regular direct child repos
        std::fs::create_dir_all(root.join("alpha/.git")).expect("alpha");
        std::fs::create_dir_all(root.join("Beta/.git")).expect("beta");
        // Non-repo directory containing a depth-2 repo (must not be returned at depth 1)
        std::fs::create_dir_all(root.join("group/deep/.git")).expect("deep");
        // Hidden backup repo and ignored dependency dir
        std::fs::create_dir_all(root.join(".git-backup-test/.git")).expect("hidden");
        std::fs::create_dir_all(root.join("node_modules/.git")).expect("node_modules");
        // Linked worktree child
        let (main, _wt) = fixture_linked_worktree(&root);
        assert!(main.ends_with("main"));

        let repos = discover_direct_child_git_repos(&root, &root);
        let names: Vec<(&str, bool)> = repos
            .iter()
            .map(|r| (r.rel_path.as_str(), r.is_worktree))
            .collect();

        assert_eq!(
            names,
            vec![
                ("alpha", false),
                ("Beta", false),
                ("main", false),
                ("wt", true),
            ]
        );
    }

    #[test]
    fn discover_direct_child_git_repos_returns_empty_when_root_is_a_repo() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize root");
        std::fs::create_dir_all(root.join(".git")).expect("root git");
        std::fs::create_dir_all(root.join("child/.git")).expect("child git");

        assert!(discover_direct_child_git_repos(&root, &root).is_empty());
    }

    #[test]
    fn validate_workspace_repo_path_enforces_workspace_boundary() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize root");
        let child = root.join("child-repo");
        std::fs::create_dir_all(child.join(".git")).expect("child git");
        let outside_dir = tempfile::tempdir().expect("outside tempdir");
        let outside = std::fs::canonicalize(outside_dir.path()).expect("canon outside");
        std::fs::create_dir_all(outside.join(".git")).expect("outside git");

        assert_eq!(
            validate_workspace_repo_path(&root, None).expect("none allowed"),
            None
        );
        assert_eq!(
            validate_workspace_repo_path(&root, Some(root.to_str().unwrap()))
                .expect("root collapses to None"),
            None
        );
        assert!(
            validate_workspace_repo_path(&root, Some(child.to_str().unwrap()))
                .expect("direct child allowed")
                .is_some()
        );
        assert!(
            validate_workspace_repo_path(&root, Some(outside.to_str().unwrap())).is_err()
        );
    }
}
