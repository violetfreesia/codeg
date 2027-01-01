use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use notify::event::ModifyKind;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;

use crate::app_error::AppCommandError;
use crate::commands::folders::{self, FileTreeNode};
use crate::git_repo::{
    discover_direct_child_git_repos, is_git_repo, NestedGitRepo, WorkspaceNestedRepo,
};
use crate::web::event_bridge::{emit_event, EventEmitter};

pub const WORKSPACE_STATE_PROTOCOL_VERSION: u16 = 1;

const WATCH_IGNORED_DIRS: &[&str] = &["__pycache__"];
const WATCH_DEBOUNCE_MS: u64 = 300;
const WATCH_MAX_BATCH_WINDOW_MS: u64 = 1_500;
const WATCH_MAX_CHANGED_PATHS: usize = 2_000;
const WATCH_EVENT_CHANNEL_CAPACITY: usize = 2_048;
const RECENT_EVENT_CAPACITY: usize = 24;
const WORKSPACE_TREE_MAX_DEPTH: usize = 2;
const NESTED_GIT_REFRESH_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceGitEntry {
    pub path: String,
    pub status: String,
    pub additions: i32,
    pub deletions: i32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkspaceDelta {
    TreeReplace { nodes: Vec<FileTreeNode> },
    GitReplace { entries: Vec<WorkspaceGitEntry> },
    NestedReposReplace { repos: Vec<WorkspaceNestedRepo> },
    Meta { reason: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceDeltaEnvelope {
    pub seq: u64,
    pub kind: String,
    pub payload: Vec<WorkspaceDelta>,
    pub requires_resync: bool,
    #[serde(default)]
    pub changed_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceStateEvent {
    pub root_path: String,
    pub seq: u64,
    pub version: u16,
    pub kind: String,
    pub payload: Vec<WorkspaceDelta>,
    pub requires_resync: bool,
    #[serde(default)]
    pub changed_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceSnapshotResponse {
    pub root_path: String,
    pub seq: u64,
    pub version: u16,
    pub full: bool,
    pub tree_snapshot: Option<Vec<FileTreeNode>>,
    pub git_snapshot: Option<Vec<WorkspaceGitEntry>>,
    #[serde(default)]
    pub nested_repos: Vec<WorkspaceNestedRepo>,
    pub deltas: Vec<WorkspaceDeltaEnvelope>,
    pub degraded: bool,
    pub is_git_repo: bool,
}

struct WorkspaceStateCore {
    root_path: String,
    seq: u64,
    tree_snapshot: Vec<FileTreeNode>,
    git_snapshot: Vec<WorkspaceGitEntry>,
    nested_repos: Vec<WorkspaceNestedRepo>,
    nested_git_entries: HashMap<String, Vec<WorkspaceGitEntry>>,
    recent_events: VecDeque<Arc<WorkspaceDeltaEnvelope>>,
    recent_capacity: usize,
    degraded: bool,
    is_git_repo: bool,
}

impl WorkspaceStateCore {
    fn new(
        root_path: String,
        tree_snapshot: Vec<FileTreeNode>,
        git_snapshot: Vec<WorkspaceGitEntry>,
        is_git_repo: bool,
    ) -> Self {
        Self {
            root_path,
            seq: 0,
            tree_snapshot,
            git_snapshot,
            nested_repos: Vec::new(),
            nested_git_entries: HashMap::new(),
            recent_events: VecDeque::new(),
            recent_capacity: RECENT_EVENT_CAPACITY,
            degraded: false,
            is_git_repo,
        }
    }

    fn with_nested_repos(
        mut self,
        nested_repos: Vec<WorkspaceNestedRepo>,
        nested_git_entries: HashMap<String, Vec<WorkspaceGitEntry>>,
    ) -> Self {
        self.nested_repos = nested_repos;
        self.nested_git_entries = nested_git_entries;
        self
    }

    fn append_event(
        &mut self,
        kind: String,
        payload: Vec<WorkspaceDelta>,
        requires_resync: bool,
        changed_paths: Vec<String>,
    ) -> WorkspaceStateEvent {
        self.seq += 1;

        if !requires_resync {
            self.apply_payload(&payload);
        }

        let envelope = Arc::new(WorkspaceDeltaEnvelope {
            seq: self.seq,
            kind: kind.clone(),
            payload: payload.clone(),
            requires_resync,
            changed_paths: changed_paths.clone(),
        });
        self.push_recent_event(envelope);

        WorkspaceStateEvent {
            root_path: self.root_path.clone(),
            seq: self.seq,
            version: WORKSPACE_STATE_PROTOCOL_VERSION,
            kind,
            payload,
            requires_resync,
            changed_paths,
        }
    }

    fn snapshot(&self, since_seq: Option<u64>) -> WorkspaceSnapshotResponse {
        if let Some(since) = since_seq {
            if self.can_replay_from(since) {
                let deltas = self
                    .recent_events
                    .iter()
                    .filter(|event| event.seq > since)
                    .map(|event| (**event).clone())
                    .collect::<Vec<_>>();

                return WorkspaceSnapshotResponse {
                    root_path: self.root_path.clone(),
                    seq: self.seq,
                    version: WORKSPACE_STATE_PROTOCOL_VERSION,
                    full: false,
                    tree_snapshot: None,
                    git_snapshot: None,
                    nested_repos: self.nested_repos.clone(),
                    deltas,
                    degraded: self.degraded,
                    is_git_repo: self.is_git_repo,
                };
            }
        }

        WorkspaceSnapshotResponse {
            root_path: self.root_path.clone(),
            seq: self.seq,
            version: WORKSPACE_STATE_PROTOCOL_VERSION,
            full: true,
            tree_snapshot: Some(self.tree_snapshot.clone()),
            git_snapshot: Some(self.git_snapshot.clone()),
            nested_repos: self.nested_repos.clone(),
            deltas: Vec::new(),
            degraded: self.degraded,
            is_git_repo: self.is_git_repo,
        }
    }

    fn apply_payload(&mut self, payload: &[WorkspaceDelta]) {
        for delta in payload {
            match delta {
                WorkspaceDelta::TreeReplace { nodes } => {
                    self.tree_snapshot = nodes.clone();
                }
                WorkspaceDelta::GitReplace { entries } => {
                    self.git_snapshot = entries.clone();
                }
                WorkspaceDelta::NestedReposReplace { repos } => {
                    self.nested_repos = repos.clone();
                }
                WorkspaceDelta::Meta { .. } => {}
            }
        }
    }

    fn push_recent_event(&mut self, event: Arc<WorkspaceDeltaEnvelope>) {
        // Tree/Git/NestedRepos replace deltas are idempotent full snapshots — keeping older
        // copies wastes memory and doesn't change replay outcomes. Strip the
        // same-kind deltas from earlier envelopes but preserve their seq slot
        // and `changed_paths` so strict seq continuity and lazy-load
        // invalidation still work.
        let has_tree_replace = event
            .payload
            .iter()
            .any(|delta| matches!(delta, WorkspaceDelta::TreeReplace { .. }));
        let has_git_replace = event
            .payload
            .iter()
            .any(|delta| matches!(delta, WorkspaceDelta::GitReplace { .. }));
        let has_nested_repos_replace = event
            .payload
            .iter()
            .any(|delta| matches!(delta, WorkspaceDelta::NestedReposReplace { .. }));

        if has_tree_replace || has_git_replace || has_nested_repos_replace {
            for slot in self.recent_events.iter_mut() {
                let needs_rewrite = slot.payload.iter().any(|delta| match delta {
                    WorkspaceDelta::TreeReplace { .. } => has_tree_replace,
                    WorkspaceDelta::GitReplace { .. } => has_git_replace,
                    WorkspaceDelta::NestedReposReplace { .. } => has_nested_repos_replace,
                    WorkspaceDelta::Meta { .. } => false,
                });
                if !needs_rewrite {
                    continue;
                }
                let remaining: Vec<WorkspaceDelta> = slot
                    .payload
                    .iter()
                    .filter(|delta| match delta {
                        WorkspaceDelta::TreeReplace { .. } => !has_tree_replace,
                        WorkspaceDelta::GitReplace { .. } => !has_git_replace,
                        WorkspaceDelta::NestedReposReplace { .. } => !has_nested_repos_replace,
                        WorkspaceDelta::Meta { .. } => true,
                    })
                    .cloned()
                    .collect();
                *slot = Arc::new(WorkspaceDeltaEnvelope {
                    seq: slot.seq,
                    kind: slot.kind.clone(),
                    payload: remaining,
                    requires_resync: slot.requires_resync,
                    changed_paths: slot.changed_paths.clone(),
                });
            }
        }

        self.recent_events.push_back(event);
        while self.recent_events.len() > self.recent_capacity {
            let _ = self.recent_events.pop_front();
        }
    }

    fn can_replay_from(&self, since_seq: u64) -> bool {
        if since_seq == self.seq {
            return true;
        }

        if since_seq > self.seq {
            return false;
        }

        let Some(first) = self.recent_events.front() else {
            return false;
        };

        let min_since = first.seq.saturating_sub(1);
        since_seq >= min_since
    }
}

struct WorkspaceStreamEntry {
    root_canonical: PathBuf,
    root_display: String,
    watcher: Option<RecommendedWatcher>,
    task: Option<tokio::task::JoinHandle<()>>,
    ref_count: usize,
    // Number of subscribers that consume tree/git snapshots (aux file tree,
    // git panels). File-tab watchers subscribe paths-only: while this count
    // is zero the watch loop skips the per-batch tree walk and git status
    // scan entirely and emits `changed_paths`-only meta envelopes, so the
    // cost of watching N folders for open tabs scales with FS events, not
    // with repository size. Shared with the flush task via Arc.
    full_subscribers: Arc<AtomicUsize>,
    state: Arc<Mutex<WorkspaceStateCore>>,
    // Registration with workspace file search while the watcher is live: its
    // cached snapshot of this root is kept current from our batches.
    search_watch: Option<u64>,
}

static WORKSPACE_STREAMS: LazyLock<Mutex<HashMap<String, WorkspaceStreamEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Default)]
struct WatchEventBatch {
    changed_paths: HashSet<String>,
    // Subset created, removed or renamed (anything but a content/metadata
    // change), for workspace file search.
    structural_paths: HashSet<String>,
    has_create: bool,
    has_remove: bool,
    overflowed: bool,
}

impl WatchEventBatch {
    fn clear(&mut self) {
        self.changed_paths.clear();
        self.structural_paths.clear();
        self.has_create = false;
        self.has_remove = false;
        self.overflowed = false;
    }

    fn is_empty(&self) -> bool {
        !self.overflowed && self.changed_paths.is_empty()
    }

    fn ingest_event(
        &mut self,
        root_canonical: &Path,
        git_watch_dirs: &[GitWatchDir],
        event: notify::Event,
    ) {
        // The OS dropped events (inotify queue overflow, FSEvents
        // must-scan-subdirs): notify reports that as a successful event with
        // the rescan flag, usually of kind `Other`, so check before filtering.
        if event.need_rescan() {
            self.overflowed = true;
            self.changed_paths.clear();
            self.structural_paths.clear();
            return;
        }

        if !should_emit_watch_event(&event.kind) {
            return;
        }

        if self.overflowed {
            return;
        }

        let structural = !matches!(
            event.kind,
            EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Metadata(_))
        );
        let mut has_relevant_path = false;
        for path in event.paths {
            let Some(relative) = classify_watch_path(&path, root_canonical, git_watch_dirs) else {
                continue;
            };

            if structural {
                self.structural_paths.insert(relative.clone());
            }
            self.changed_paths.insert(relative);
            has_relevant_path = true;
            if self.changed_paths.len() > WATCH_MAX_CHANGED_PATHS {
                self.overflowed = true;
                self.changed_paths.clear();
                self.structural_paths.clear();
                break;
            }
        }

        if !has_relevant_path {
            return;
        }

        match event.kind {
            EventKind::Create(_) => self.has_create = true,
            EventKind::Remove(_) => self.has_remove = true,
            _ => {}
        }
    }

    fn kind(&self, root_canonical: &Path) -> String {
        let has_missing_path = !self.has_remove
            && !self.overflowed
            && self.changed_paths.iter().any(|p| {
                // Synthetic `.git/*` entries (a linked worktree's external
                // metadata, mapped in via `classify_watch_path`) resolve to
                // nothing under the working dir, so probing `root/join` would
                // always report "missing" and misclassify a metadata modify as
                // a remove → a spurious tree scan. They never denote a
                // working-tree structural change, so exclude them.
                !is_git_metadata_rel_path(p) && !root_canonical.join(p).exists()
            });

        if self.has_remove || has_missing_path {
            "remove".to_string()
        } else if self.has_create {
            "create".to_string()
        } else {
            "modify".to_string()
        }
    }
}

fn normalize_slash_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn is_git_metadata_rel_path(path: &str) -> bool {
    if path == ".git" || path.starts_with(".git/") {
        return true;
    }
    if let Some((first, rest)) = path.split_once('/') {
        if !first.is_empty() && !first.starts_with('.') {
            return rest == ".git" || rest.starts_with(".git/");
        }
    }
    false
}

fn is_gitignore_rel_path(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy() == ".gitignore")
        .unwrap_or(false)
}

fn canonicalize_watch_root(root: &Path) -> Result<(PathBuf, String), AppCommandError> {
    let canonical = std::fs::canonicalize(root).map_err(|e| {
        AppCommandError::not_found("Unable to resolve workspace root").with_detail(e.to_string())
    })?;
    let key = normalize_slash_path(&canonical);
    Ok((canonical, key))
}

fn is_codeg_edit_temp_path(path: &Path) -> bool {
    path.file_name()
        .map(|name| {
            let name = name.to_string_lossy();
            name.starts_with(".codeg-edit-") && name.ends_with(".tmp")
        })
        .unwrap_or(false)
}

fn git_check_ignored_paths(
    repo_path: &str,
    paths: &[String],
) -> Result<HashSet<String>, AppCommandError> {
    if paths.is_empty() {
        return Ok(HashSet::new());
    }

    let mut child = crate::process::std_command("git")
        .arg("--no-optional-locks")
        .args(["check-ignore", "--stdin", "-z"])
        .current_dir(repo_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(AppCommandError::io)?;

    if let Some(mut stdin) = child.stdin.take() {
        for path in paths {
            stdin
                .write_all(path.as_bytes())
                .map_err(AppCommandError::io)?;
            stdin.write_all(&[0]).map_err(AppCommandError::io)?;
        }
    }

    let output = child.wait_with_output().map_err(AppCommandError::io)?;

    // Exit code 1 means "no matches", which is expected.
    if !output.status.success() && output.status.code() != Some(1) {
        return Err(AppCommandError::external_command(
            "git check-ignore failed",
            String::from_utf8_lossy(&output.stderr).to_string(),
        ));
    }

    let mut ignored = HashSet::new();
    for raw in output.stdout.split(|byte| *byte == 0) {
        if raw.is_empty() {
            continue;
        }
        ignored.insert(String::from_utf8_lossy(raw).to_string());
    }
    Ok(ignored)
}

#[derive(Clone, Copy)]
struct GitignoreCacheEntry {
    ignored: bool,
    expires_at: Instant,
}

const GITIGNORE_CACHE_TTL: Duration = Duration::from_secs(30);
const GITIGNORE_CACHE_MAX_ENTRIES: usize = 4_096;

static GITIGNORE_CACHE: LazyLock<Mutex<HashMap<(String, String), GitignoreCacheEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn gitignore_cache_lookup(root: &str, path: &str) -> Option<bool> {
    let mut cache = GITIGNORE_CACHE.lock().ok()?;
    let key = (root.to_string(), path.to_string());
    let entry = *cache.get(&key)?;
    if entry.expires_at <= Instant::now() {
        cache.remove(&key);
        return None;
    }
    Some(entry.ignored)
}

fn gitignore_cache_put_batch(root: &str, results: impl IntoIterator<Item = (String, bool)>) {
    let Ok(mut cache) = GITIGNORE_CACHE.lock() else {
        return;
    };

    if cache.len() >= GITIGNORE_CACHE_MAX_ENTRIES {
        let mut sorted: Vec<_> = cache
            .iter()
            .map(|(k, v)| (k.clone(), v.expires_at))
            .collect();
        sorted.sort_by_key(|(_, exp)| *exp);
        let drop_count = cache.len() / 4;
        for (k, _) in sorted.into_iter().take(drop_count) {
            cache.remove(&k);
        }
    }

    let expires_at = Instant::now() + GITIGNORE_CACHE_TTL;
    for (path, ignored) in results {
        cache.insert(
            (root.to_string(), path),
            GitignoreCacheEntry {
                ignored,
                expires_at,
            },
        );
    }
}

fn gitignore_cache_invalidate_root(root: &str) {
    let Ok(mut cache) = GITIGNORE_CACHE.lock() else {
        return;
    };
    cache.retain(|(r, _), _| r != root);
}

async fn should_refresh_git_status_for_paths(root_display: &str, changed_paths: &[String]) -> bool {
    if changed_paths.is_empty() {
        return true;
    }

    let mut candidates: Vec<String> = Vec::new();
    for path in changed_paths {
        if is_git_metadata_rel_path(path) || is_gitignore_rel_path(path) {
            // `.gitignore` or `.git/*` changed — our ignore cache is likely
            // stale; drop it before returning.
            gitignore_cache_invalidate_root(root_display);
            return true;
        }
        candidates.push(path.clone());
    }

    if candidates.is_empty() {
        return false;
    }

    let mut missing: Vec<String> = Vec::new();
    for path in &candidates {
        match gitignore_cache_lookup(root_display, path) {
            Some(false) => return true, // cached non-ignored → must refresh
            Some(true) => {}
            None => missing.push(path.clone()),
        }
    }

    if missing.is_empty() {
        // All candidates were cached as ignored — nothing to refresh.
        return false;
    }

    let repo_path = root_display.to_string();
    let missing_for_check = missing.clone();
    let ignored = match tokio::task::spawn_blocking(move || {
        git_check_ignored_paths(&repo_path, &missing_for_check)
    })
    .await
    {
        Ok(Ok(ignored)) => ignored,
        // Fail safe: if detection fails, keep current behavior and refresh status.
        _ => return true,
    };

    let results: Vec<(String, bool)> = missing
        .iter()
        .map(|path| (path.clone(), ignored.contains(path.as_str())))
        .collect();
    let should_refresh = results.iter().any(|(_, is_ignored)| !is_ignored);
    gitignore_cache_put_batch(root_display, results);

    should_refresh
}

fn is_allowed_git_watch_path(relative: &Path) -> bool {
    let mut components = relative.components();

    let Some(Component::Normal(first)) = components.next() else {
        return false;
    };
    if first.to_string_lossy() != ".git" {
        return false;
    }

    let Some(Component::Normal(second)) = components.next() else {
        return true;
    };

    let second_name = second.to_string_lossy();
    match second_name.as_ref() {
        "HEAD" | "index" | "packed-refs" | "FETCH_HEAD" | "ORIG_HEAD" | "MERGE_HEAD"
        | "CHERRY_PICK_HEAD" | "REVERT_HEAD" => true,
        "refs" => {
            let Some(Component::Normal(scope)) = components.next() else {
                return true;
            };
            matches!(
                scope.to_string_lossy().as_ref(),
                "heads" | "remotes" | "stash"
            )
        }
        "rebase-merge" | "rebase-apply" => true,
        _ => false,
    }
}

/// Return the suffix starting at `.git` when `relative` points inside the root
/// `.git/...` (depth 0) or a direct non-hidden child repo `<child>/.git/...`
/// (depth 1). Deeper `.git` segments (e.g. `node_modules/pkg/.git/...`) are
/// ignored so they never bypass `WATCH_IGNORED_DIRS` or trigger spurious git
/// refreshes.
fn git_subpath_from_relative(relative: &Path) -> Option<PathBuf> {
    let mut iter = relative.components();
    let Component::Normal(first) = iter.next()? else {
        return None;
    };
    let first_name = first.to_string_lossy();
    if first_name == ".git" {
        let mut subpath = PathBuf::from(".git");
        for rest in iter {
            subpath.push(rest.as_os_str());
        }
        return Some(subpath);
    }
    if first_name.starts_with('.')
        || WATCH_IGNORED_DIRS.contains(&first_name.as_ref())
        || matches!(
            first_name.as_ref(),
            "node_modules" | "target" | "dist" | "build" | "out" | "vendor"
        )
    {
        return None;
    }
    if let Some(Component::Normal(second)) = iter.next() {
        if second.to_string_lossy() == ".git" {
            let mut subpath = PathBuf::from(".git");
            for rest in iter {
                subpath.push(rest.as_os_str());
            }
            return Some(subpath);
        }
    }
    None
}

fn is_ignored_watch_path(path: &Path, root: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };

    if is_codeg_edit_temp_path(relative) {
        return true;
    }

    if relative.components().any(|component| {
        let Component::Normal(name) = component else {
            return false;
        };
        let component_name = name.to_string_lossy();
        WATCH_IGNORED_DIRS
            .iter()
            .any(|ignored| *ignored == component_name.as_ref())
    }) {
        return true;
    }

    if let Some(git_subpath) = git_subpath_from_relative(relative) {
        return !is_allowed_git_watch_path(&git_subpath);
    }

    false
}

/// A directory outside the working tree that holds git metadata for a linked
/// worktree, paired with the logical `.git`-relative prefix its contents map
/// onto. An event under `path` becomes `<logical_base>/<rel>` and then flows
/// through [`is_allowed_git_watch_path`] exactly like a normal repo's in-tree
/// `.git`, so the same subset of metadata files drives a git-status refresh.
#[derive(Clone, Debug, PartialEq, Eq)]
struct GitWatchDir {
    path: PathBuf,
    logical_base: String,
}

/// Resolve a raw watched path to the root-relative form recorded in a batch, or
/// `None` when the path should be dropped.
///
/// - Paths under the working directory map to their real relative path, minus
///   ignored dirs and disallowed `.git` entries (unchanged behavior).
/// - Paths under one of a linked worktree's external git-metadata dirs
///   (`git_watch_dirs`, which live OUTSIDE the working directory — see
///   [`resolve_worktree_git_watch_dirs`]) map to a synthetic
///   `<logical_base>/<rel>` and are kept only when [`is_allowed_git_watch_path`]
///   accepts them. This routes a worktree's external `index`/`HEAD`/`ORIG_HEAD`
///   (private dir) and branch-ref moves (shared `refs`) through the exact same
///   metadata filter and git-status refresh path as a normal repo's in-tree
///   `.git`, so stage/commit/checkout/reset/ref-move all refresh status just
///   like they do in a plain checkout.
/// - Anything else (not under any watched root) is dropped.
fn classify_watch_path(
    path: &Path,
    root_canonical: &Path,
    git_watch_dirs: &[GitWatchDir],
) -> Option<String> {
    if let Ok(relative) = path.strip_prefix(root_canonical) {
        if is_ignored_watch_path(path, root_canonical) {
            return None;
        }
        let normalized = normalize_slash_path(relative);
        if normalized.is_empty() {
            return None;
        }
        return Some(normalized);
    }

    // Watched dirs are disjoint, so at most one strips; that match settles the
    // classification (an allowed metadata file → synthetic path, otherwise drop).
    for dir in git_watch_dirs {
        let Ok(relative) = path.strip_prefix(&dir.path) else {
            continue;
        };
        let normalized = normalize_slash_path(relative);
        if normalized.is_empty() {
            return None;
        }
        let synthetic = format!("{}/{normalized}", dir.logical_base);
        let git_subpath = git_subpath_from_relative(Path::new(&synthetic))?;
        if !is_allowed_git_watch_path(&git_subpath) {
            return None;
        }
        return Some(synthetic);
    }
    None
}

/// External git-metadata dirs to watch for a linked worktree so its git status
/// refreshes on stage/commit/checkout/reset/ref-move — none of which touch the
/// working directory the recursive root watch covers.
///
/// A linked worktree keeps its mutable per-checkout metadata (`index`, `HEAD`,
/// `ORIG_HEAD`) in a PRIVATE dir at `<main>/.git/worktrees/<name>`, and its
/// branch refs in the SHARED `<main>/.git/refs` (a bare `update-ref` /
/// `reset --soft` moves the current branch there without touching the private
/// dir). Both are bounded — neither contains `objects/` — so recursively
/// watching them is cheap and safe across platforms.
///
/// Returns empty for a normal repo (`.git` is a directory the root watch
/// already covers), when `.git` is absent/unreadable, and for submodules /
/// other gitlinks: their `.git` file points at a FULL repository containing
/// `objects/`, which is costly to recursively watch and out of scope here. The
/// linked-worktree signature is the `commondir` file git writes into the
/// private dir; a submodule's git dir has none. Returned paths are canonicalized
/// to match the symlink-resolved paths `notify` reports, so `strip_prefix` in
/// [`classify_watch_path`] lines up.
fn resolve_worktree_git_watch_dirs(root_canonical: &Path) -> Vec<GitWatchDir> {
    let dot_git = root_canonical.join(".git");
    let Ok(meta) = std::fs::symlink_metadata(&dot_git) else {
        return Vec::new();
    };
    // A normal repo's `.git` is a directory the root watch already covers.
    if !meta.file_type().is_file() {
        return Vec::new();
    }

    // Linked worktrees (and submodules) store `.git` as a text file
    // `gitdir: <path>` pointing at the real metadata directory.
    let Ok(contents) = std::fs::read_to_string(&dot_git) else {
        return Vec::new();
    };
    let Some(raw) = contents
        .lines()
        .find_map(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Vec::new();
    };
    let private = PathBuf::from(raw);
    let private = if private.is_absolute() {
        private
    } else {
        root_canonical.join(private)
    };
    let Ok(private) = std::fs::canonicalize(&private) else {
        return Vec::new();
    };
    // A git dir nested inside the working tree is already watched by the root.
    if private.starts_with(root_canonical) {
        return Vec::new();
    }

    // `commondir` is git's linked-worktree signature; its absence means a
    // submodule / plain gitlink (a full repo with `objects/`) — out of scope.
    let Ok(commondir_raw) = std::fs::read_to_string(private.join("commondir")) else {
        return Vec::new();
    };
    let commondir_raw = commondir_raw.trim();
    if commondir_raw.is_empty() {
        return Vec::new();
    }

    let mut dirs = vec![GitWatchDir {
        path: private.clone(),
        logical_base: ".git".to_string(),
    }];

    // Shared refs move on commit/reset/update-ref without touching the private
    // dir; watch `<common>/refs` (bounded — no `objects/`) so those refresh too.
    let common = PathBuf::from(commondir_raw);
    let common = if common.is_absolute() {
        common
    } else {
        private.join(common)
    };
    if let Ok(common_refs) = std::fs::canonicalize(common.join("refs")) {
        // Skip if it somehow lands inside an already-watched root.
        if !common_refs.starts_with(root_canonical) && !common_refs.starts_with(&private) {
            dirs.push(GitWatchDir {
                path: common_refs,
                logical_base: ".git/refs".to_string(),
            });
        }
    }

    dirs
}

/// Resolve external git metadata watch directories for direct child repos that
/// are linked worktrees pointing outside `root_canonical`.
fn resolve_nested_worktree_git_watch_dirs(
    root_canonical: &Path,
    nested_repos: &[NestedGitRepo],
) -> Vec<GitWatchDir> {
    let mut dirs = Vec::new();
    let mut seen_paths = HashSet::new();
    for repo in nested_repos {
        if !repo.is_worktree {
            continue;
        }
        let Ok(child_canonical) = std::fs::canonicalize(root_canonical.join(&repo.rel_path)) else {
            continue;
        };
        for dir in resolve_worktree_git_watch_dirs(&child_canonical) {
            if dir.path.starts_with(root_canonical) || !seen_paths.insert(dir.path.clone()) {
                continue;
            }
            dirs.push(GitWatchDir {
                path: dir.path,
                logical_base: format!("{}/{}", repo.rel_path, dir.logical_base),
            });
        }
    }
    dirs
}

fn should_emit_watch_event(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    )
}

fn normalize_git_status_path(path: &str) -> String {
    let normalized = path.trim().replace('\\', "/");
    if let Some(index) = normalized.rfind(" -> ") {
        return normalized[index + 4..]
            .trim()
            .trim_end_matches('/')
            .to_string();
    }
    normalized.trim_end_matches('/').to_string()
}

/// The path `git status` gives the file numstat counted: for a rename, its new
/// side (see [`folders::numstat_rename_sides`]).
fn normalize_numstat_path(path: &str) -> String {
    let trimmed = path.trim().replace('\\', "/");
    match folders::numstat_rename_sides(&trimmed) {
        Some((_, new)) => new,
        None => trimmed,
    }
}

fn parse_numstat_value(raw: &str) -> i32 {
    raw.trim().parse::<i32>().unwrap_or(0)
}

async fn git_numstat_map(path: &str) -> HashMap<String, (i32, i32)> {
    async fn run_numstat(path: &str, args: &[&str]) -> Option<HashMap<String, (i32, i32)>> {
        // Unquoted paths, as `folders::git_status` asks for: these keys are
        // looked up by its paths, and by default git prints a non-ASCII one
        // C-quoted and octal-escaped (`"docs/\351\234\200..."`).
        let output = crate::process::tokio_command("git")
            .arg("--no-optional-locks")
            .args(["-c", "core.quotePath=false"])
            .args(args)
            .current_dir(path)
            .output()
            .await
            .ok()?;

        if !output.status.success() {
            return None;
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut map = HashMap::new();
        for line in stdout.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let mut parts = line.splitn(3, '\t');
            let Some(add_raw) = parts.next() else {
                continue;
            };
            let Some(del_raw) = parts.next() else {
                continue;
            };
            let Some(path_raw) = parts.next() else {
                continue;
            };
            let parsed_path = normalize_numstat_path(path_raw);
            if parsed_path.is_empty() {
                continue;
            }
            map.insert(
                parsed_path,
                (parse_numstat_value(add_raw), parse_numstat_value(del_raw)),
            );
        }

        Some(map)
    }

    if let Some(map) = run_numstat(path, &["diff", "--numstat", "HEAD"]).await {
        return map;
    }

    run_numstat(path, &["diff", "--numstat", "--cached"])
        .await
        .unwrap_or_default()
}

async fn collect_git_snapshot(path: &str) -> Result<Vec<WorkspaceGitEntry>, AppCommandError> {
    // status + numstat don't depend on each other; run concurrently to cut
    // per-flush latency roughly in half on large repos.
    let (status_entries, stats) = tokio::join!(
        folders::git_status(path.to_string(), Some(true)),
        git_numstat_map(path),
    );
    let status_entries = status_entries?;

    let mut result = status_entries
        .into_iter()
        .filter_map(|entry| {
            let normalized_path = normalize_git_status_path(&entry.file);
            if normalized_path.is_empty() {
                return None;
            }
            let (additions, deletions) = stats.get(&normalized_path).cloned().unwrap_or((0, 0));
            Some(WorkspaceGitEntry {
                path: normalized_path,
                status: entry.status,
                additions,
                deletions,
            })
        })
        .collect::<Vec<_>>();

    result.sort_by(|a, b| {
        a.path
            .to_lowercase()
            .cmp(&b.path.to_lowercase())
            .then(a.path.cmp(&b.path))
    });

    Ok(result)
}

fn flatten_nested_git_entries(
    entries_by_repo: &HashMap<String, Vec<WorkspaceGitEntry>>,
) -> Vec<WorkspaceGitEntry> {
    let mut flattened = Vec::new();
    for entries in entries_by_repo.values() {
        flattened.extend(entries.iter().cloned());
    }
    flattened.sort_by(|a, b| {
        a.path
            .to_lowercase()
            .cmp(&b.path.to_lowercase())
            .then(a.path.cmp(&b.path))
    });
    flattened
}

struct CollectedNestedRepo {
    rel_path: String,
    summary: Option<WorkspaceNestedRepo>,
    entries: Option<Vec<WorkspaceGitEntry>>,
}

async fn collect_single_nested_repo(repo: NestedGitRepo) -> CollectedNestedRepo {
    let (head_result, git_result) = tokio::join!(
        folders::resolve_git_head(&repo.abs_path),
        collect_git_snapshot(&repo.abs_path),
    );
    let prefix = format!("{}/", repo.rel_path);
    let entries = git_result.ok().map(|list| {
        list.into_iter()
            .map(|mut entry| {
                entry.path = format!("{prefix}{}", entry.path);
                entry
            })
            .collect::<Vec<_>>()
    });

    let summary = head_result.ok().map(|head| WorkspaceNestedRepo {
        rel_path: repo.rel_path.clone(),
        abs_path: repo.abs_path,
        name: repo.name,
        branch: head.branch,
        detached: head.detached,
        short_sha: head.short_sha,
        is_worktree: repo.is_worktree,
    });

    CollectedNestedRepo {
        rel_path: repo.rel_path,
        summary,
        entries,
    }
}

async fn collect_nested_repos_batch(repos: Vec<NestedGitRepo>) -> Vec<CollectedNestedRepo> {
    if repos.is_empty() {
        return Vec::new();
    }
    let semaphore = Arc::new(tokio::sync::Semaphore::new(NESTED_GIT_REFRESH_CONCURRENCY));
    let mut handles = Vec::with_capacity(repos.len());
    for repo in repos {
        let sem = Arc::clone(&semaphore);
        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            collect_single_nested_repo(repo).await
        }));
    }

    let mut results = Vec::with_capacity(handles.len());
    for handle in handles {
        if let Ok(item) = handle.await {
            results.push(item);
        }
    }
    results.sort_by(|a, b| {
        a.rel_path
            .to_lowercase()
            .cmp(&b.rel_path.to_lowercase())
            .then(a.rel_path.cmp(&b.rel_path))
    });
    results
}

async fn collect_all_nested_repos_state(
    root_display: &str,
    root_canonical: &Path,
) -> (
    Vec<WorkspaceNestedRepo>,
    HashMap<String, Vec<WorkspaceGitEntry>>,
    Vec<WorkspaceGitEntry>,
) {
    let discovered = discover_direct_child_git_repos(Path::new(root_display), root_canonical);
    if discovered.is_empty() {
        return (Vec::new(), HashMap::new(), Vec::new());
    }
    let fallback_by_rel: HashMap<String, NestedGitRepo> = discovered
        .iter()
        .cloned()
        .map(|r| (r.rel_path.clone(), r))
        .collect();
    let batch = collect_nested_repos_batch(discovered).await;
    let mut summaries = Vec::with_capacity(batch.len());
    let mut entries_by_repo = HashMap::with_capacity(batch.len());
    for item in batch {
        let summary = item.summary.unwrap_or_else(|| {
            let base = &fallback_by_rel[&item.rel_path];
            WorkspaceNestedRepo {
                rel_path: base.rel_path.clone(),
                abs_path: base.abs_path.clone(),
                name: base.name.clone(),
                branch: None,
                detached: false,
                short_sha: None,
                is_worktree: base.is_worktree,
            }
        });
        entries_by_repo.insert(item.rel_path, item.entries.unwrap_or_default());
        summaries.push(summary);
    }
    let flattened = flatten_nested_git_entries(&entries_by_repo);
    (summaries, entries_by_repo, flattened)
}

fn is_top_level_repo_structural_path(path: &str) -> bool {
    let Some((first, rest)) = path.split_once('/') else {
        return true;
    };
    !first.starts_with('.') && rest == ".git"
}

fn group_changed_paths_by_direct_child(changed_paths: &[String]) -> HashMap<String, Vec<String>> {
    let mut grouped: HashMap<String, Vec<String>> = HashMap::new();
    for path in changed_paths {
        if let Some((first, rest)) = path.split_once('/') {
            if !first.is_empty() && !rest.is_empty() {
                grouped
                    .entry(first.to_string())
                    .or_default()
                    .push(rest.to_string());
            }
        }
    }
    grouped
}

struct NestedRefreshUpdate {
    kept_rel_paths: Option<HashSet<String>>,
    discovered_fallback: HashMap<String, NestedGitRepo>,
    collected: Vec<CollectedNestedRepo>,
}

async fn flush_watch_batch(
    state: &Arc<Mutex<WorkspaceStateCore>>,
    emitter: &EventEmitter,
    root_display: &str,
    root_canonical: &Path,
    full_subscribers: &AtomicUsize,
    batch: &WatchEventBatch,
) {
    if batch.is_empty() {
        return;
    }

    crate::commands::workspace_file_search::watch_changed(
        root_canonical,
        &batch.changed_paths,
        &batch.structural_paths,
        batch.overflowed,
    );

    let event_kind_hint = batch.kind(root_canonical);
    let changed_paths = if batch.overflowed {
        Vec::new()
    } else {
        let mut paths = batch.changed_paths.iter().cloned().collect::<Vec<_>>();
        paths.sort();
        paths
    };

    // Paths-only lite mode: with no tree/git subscriber on this root, the
    // batch costs nothing beyond the (already-debounced) FS events — no
    // tree walk, no `git status`, no check-ignore subprocess. Subscribers
    // that only track open file tabs still receive the `changed_paths`
    // meta envelope below. Read per batch so a full subscriber joining
    // mid-stream upgrades the very next batch.
    let wants_tree_git = full_subscribers.load(Ordering::Acquire) > 0;

    let should_refresh_tree =
        wants_tree_git && (batch.overflowed || event_kind_hint != "modify");
    let is_git = wants_tree_git && is_git_repo(root_canonical);
    let should_refresh_git = is_git
        && (batch.overflowed
            || should_refresh_git_status_for_paths(root_display, &changed_paths).await);

    let mut payload = Vec::new();
    let mut refreshed_tree: Option<Vec<FileTreeNode>> = None;
    let mut refreshed_git: Option<Vec<WorkspaceGitEntry>> = None;
    // Nested-repo incremental refresh outcome when `!is_git`.
    let mut nested_update: Option<NestedRefreshUpdate> = None;

    // Refresh failures are logged and silently skipped. Emitting a
    // `resync_hint` on every failure creates a feedback loop when the
    // failure is persistent (e.g. tree enum hits a permission-denied
    // subdir, git is unreachable), because the frontend would re-fetch
    // the same stored resync_hint event on every watch tick.
    if should_refresh_tree {
        match folders::get_file_tree(root_display.to_string(), Some(WORKSPACE_TREE_MAX_DEPTH)).await
        {
            Ok(tree) => refreshed_tree = Some(tree),
            Err(err) => tracing::error!(
                "[workspace-state-watch] tree refresh failed for {}: {}",
                root_display, err
            ),
        }
    }

    if should_refresh_git {
        match collect_git_snapshot(root_display).await {
            Ok(git_snapshot) => refreshed_git = Some(git_snapshot),
            Err(err) => tracing::error!(
                "[workspace-state-watch] git refresh failed for {}: {}",
                root_display, err
            ),
        }
    } else if wants_tree_git && !is_git {
        let existing_repos: Vec<WorkspaceNestedRepo> = state
            .lock()
            .ok()
            .map(|g| g.nested_repos.clone())
            .unwrap_or_default();
        let existing_rel_set: HashSet<String> =
            existing_repos.iter().map(|r| r.rel_path.clone()).collect();
        let has_unknown_child_git_event = changed_paths.iter().any(|p| {
            p.split_once('/').is_some_and(|(first, rest)| {
                !first.is_empty()
                    && !first.starts_with('.')
                    && !existing_rel_set.contains(first)
                    && (rest == ".git" || rest.starts_with(".git/"))
            })
        });
        let need_rediscover = batch.overflowed
            || has_unknown_child_git_event
            || (event_kind_hint != "modify"
                && (existing_repos.is_empty()
                    || changed_paths
                        .iter()
                        .any(|p| is_top_level_repo_structural_path(p))));

        let (kept_rel_paths, candidate_repos): (Option<HashSet<String>>, Vec<NestedGitRepo>) =
            if need_rediscover {
                let discovered =
                    discover_direct_child_git_repos(Path::new(root_display), root_canonical);
                let kept: HashSet<String> =
                    discovered.iter().map(|r| r.rel_path.clone()).collect();
                (Some(kept), discovered)
            } else {
                let candidates = existing_repos
                    .iter()
                    .map(|r| NestedGitRepo {
                        rel_path: r.rel_path.clone(),
                        abs_path: r.abs_path.clone(),
                        name: r.name.clone(),
                        is_worktree: r.is_worktree,
                    })
                    .collect();
                (None, candidates)
            };

        let discovered_fallback: HashMap<String, NestedGitRepo> = candidate_repos
            .iter()
            .cloned()
            .map(|r| (r.rel_path.clone(), r))
            .collect();
        let grouped = group_changed_paths_by_direct_child(&changed_paths);

        let mut dirty_repos = Vec::new();
        for repo in candidate_repos {
            let is_new = !existing_rel_set.contains(&repo.rel_path);
            if batch.overflowed || is_new {
                dirty_repos.push(repo);
                continue;
            }
            if let Some(sub_paths) = grouped.get(&repo.rel_path) {
                if should_refresh_git_status_for_paths(&repo.abs_path, sub_paths).await {
                    dirty_repos.push(repo);
                }
            }
        }

        let removed_any = kept_rel_paths.as_ref().is_some_and(|kept| {
            existing_rel_set.iter().any(|rel| !kept.contains(rel))
        });

        if !dirty_repos.is_empty() || removed_any {
            let collected = collect_nested_repos_batch(dirty_repos).await;
            nested_update = Some(NestedRefreshUpdate {
                kept_rel_paths,
                discovered_fallback,
                collected,
            });
        }
    }

    let event = {
        let mut guard = match state.lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };

        // Keep the cached git-presence flag in sync with the filesystem.
        // When it flips, the snapshot response carries the new value, and the
        // emitted event carries `requires_resync=true` so the frontend re-fetches
        // to align its isGitRepo view. Skipped entirely in paths-only mode:
        // `is_git` was not computed there, and no subscriber consumes the flag.
        let git_presence_changed = wants_tree_git && guard.is_git_repo != is_git;
        if git_presence_changed {
            guard.is_git_repo = is_git;
        }

        if let Some(tree) = refreshed_tree {
            if tree != guard.tree_snapshot {
                payload.push(WorkspaceDelta::TreeReplace { nodes: tree });
            }
        }
        if is_git {
            if !guard.nested_repos.is_empty() {
                guard.nested_repos.clear();
                guard.nested_git_entries.clear();
                payload.push(WorkspaceDelta::NestedReposReplace { repos: Vec::new() });
            }
            if let Some(git_snapshot) = refreshed_git {
                if git_snapshot != guard.git_snapshot {
                    payload.push(WorkspaceDelta::GitReplace {
                        entries: git_snapshot,
                    });
                }
            }
        } else if let Some(NestedRefreshUpdate {
            kept_rel_paths,
            discovered_fallback,
            collected,
        }) = nested_update
        {
            let mut repos_by_rel: HashMap<String, WorkspaceNestedRepo> = guard
                .nested_repos
                .iter()
                .cloned()
                .map(|r| (r.rel_path.clone(), r))
                .collect();

            if let Some(kept) = kept_rel_paths {
                repos_by_rel.retain(|rel, _| kept.contains(rel));
                guard.nested_git_entries.retain(|rel, _| kept.contains(rel));
            }
            for item in collected {
                // Only overwrite cached entries/summary when git succeeded so a
                // transient lock failure never wipes the UI's view of that repo.
                if let Some(entries) = item.entries {
                    guard
                        .nested_git_entries
                        .insert(item.rel_path.clone(), entries);
                } else {
                    guard.nested_git_entries.entry(item.rel_path.clone()).or_default();
                }
                if let Some(summary) = item.summary {
                    repos_by_rel.insert(item.rel_path, summary);
                } else if !repos_by_rel.contains_key(&item.rel_path) {
                    if let Some(base) = discovered_fallback.get(&item.rel_path) {
                        repos_by_rel.insert(
                            item.rel_path.clone(),
                            WorkspaceNestedRepo {
                                rel_path: base.rel_path.clone(),
                                abs_path: base.abs_path.clone(),
                                name: base.name.clone(),
                                branch: None,
                                detached: false,
                                short_sha: None,
                                is_worktree: base.is_worktree,
                            },
                        );
                    }
                }
            }

            let mut next_repos: Vec<WorkspaceNestedRepo> = repos_by_rel.into_values().collect();
            next_repos.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then(a.name.cmp(&b.name))
            });
            let next_git = flatten_nested_git_entries(&guard.nested_git_entries);

            if next_repos != guard.nested_repos {
                payload.push(WorkspaceDelta::NestedReposReplace { repos: next_repos });
            }
            if next_git != guard.git_snapshot {
                payload.push(WorkspaceDelta::GitReplace { entries: next_git });
            }
        } else if wants_tree_git
            && !is_git
            && guard.nested_repos.is_empty()
            && !guard.git_snapshot.is_empty()
        {
            // .git vanished (or was never there) and no nested repos exist —
            // clear stale git data so the UI stops showing obsolete files.
            payload.push(WorkspaceDelta::GitReplace {
                entries: Vec::new(),
            });
        }

        // Presence flip with no data delta (e.g. `git init` in a clean folder)
        // still needs to wake the frontend, otherwise the snapshot flag never
        // propagates until an unrelated change happens.
        if git_presence_changed && payload.is_empty() {
            payload.push(WorkspaceDelta::Meta {
                reason: format!("is_git_repo_changed:{is_git}"),
            });
        }

        // Surface FS activity that doesn't otherwise change tree/git snapshots
        // (e.g. files added/removed in a directory beyond WORKSPACE_TREE_MAX_DEPTH,
        // gitignored / non-git-repo changes, or ANY activity in paths-only
        // mode). The envelope's `changed_paths` lets the frontend invalidate
        // lazy-loaded overrides and reconcile open file tabs. An overflowed
        // batch must also get through with EMPTY changed_paths — consumers
        // treat that as "cannot enumerate, sweep everything".
        if payload.is_empty() && (!changed_paths.is_empty() || batch.overflowed) {
            payload.push(WorkspaceDelta::Meta {
                reason: "fs_events".to_string(),
            });
        }

        if payload.is_empty() {
            return;
        }

        let kind = if payload
            .iter()
            .any(|delta| matches!(delta, WorkspaceDelta::TreeReplace { .. }))
        {
            "fs_delta".to_string()
        } else if payload.iter().any(|delta| {
            matches!(
                delta,
                WorkspaceDelta::GitReplace { .. } | WorkspaceDelta::NestedReposReplace { .. }
            )
        }) {
            "git_delta".to_string()
        } else {
            "meta".to_string()
        };

        guard.append_event(kind, payload, git_presence_changed, changed_paths)
    };

    emit_event(emitter, "folder://workspace-state-event", event);
}

#[allow(clippy::too_many_arguments)]
async fn run_workspace_watch_event_loop(
    mut event_rx: mpsc::Receiver<notify::Event>,
    dropped_events: Arc<AtomicBool>,
    state: Arc<Mutex<WorkspaceStateCore>>,
    emitter: EventEmitter,
    root_display: String,
    root_canonical: PathBuf,
    git_watch_dirs: Vec<GitWatchDir>,
    full_subscribers: Arc<AtomicUsize>,
) {
    let git_watch_dirs = git_watch_dirs.as_slice();
    let debounce = Duration::from_millis(WATCH_DEBOUNCE_MS);
    let max_batch_window = Duration::from_millis(WATCH_MAX_BATCH_WINDOW_MS);
    let mut batch = WatchEventBatch::default();
    let mut batch_started_at: Option<Instant> = None;

    loop {
        if dropped_events.swap(false, Ordering::AcqRel) {
            batch.overflowed = true;
            if batch_started_at.is_none() {
                batch_started_at = Some(Instant::now());
            }
        }

        if batch.is_empty() {
            match event_rx.recv().await {
                Some(event) => {
                    batch.ingest_event(&root_canonical, git_watch_dirs, event);
                    if !batch.is_empty() {
                        batch_started_at = Some(Instant::now());
                    }
                }
                None => break,
            }
        } else {
            match tokio::time::timeout(debounce, event_rx.recv()).await {
                Ok(Some(event)) => {
                    batch.ingest_event(&root_canonical, git_watch_dirs, event);
                }
                Ok(None) => {
                    flush_watch_batch(
                        &state,
                        &emitter,
                        &root_display,
                        &root_canonical,
                        &full_subscribers,
                        &batch,
                    )
                    .await;
                    break;
                }
                Err(_) => {
                    flush_watch_batch(
                        &state,
                        &emitter,
                        &root_display,
                        &root_canonical,
                        &full_subscribers,
                        &batch,
                    )
                    .await;
                    batch.clear();
                    batch_started_at = None;
                    continue;
                }
            }
        }

        while let Ok(next_event) = event_rx.try_recv() {
            batch.ingest_event(&root_canonical, git_watch_dirs, next_event);
        }

        if dropped_events.swap(false, Ordering::AcqRel) {
            batch.overflowed = true;
            if batch_started_at.is_none() {
                batch_started_at = Some(Instant::now());
            }
        }

        let should_flush = batch_started_at
            .map(|started| started.elapsed() >= max_batch_window)
            .unwrap_or(false);

        if should_flush {
            flush_watch_batch(
                &state,
                &emitter,
                &root_display,
                &root_canonical,
                &full_subscribers,
                &batch,
            )
            .await;
            batch.clear();
            batch_started_at = None;
        }
    }

    if !batch.is_empty() {
        flush_watch_batch(
            &state,
            &emitter,
            &root_display,
            &root_canonical,
            &full_subscribers,
            &batch,
        )
        .await;
    }
}

// Refresh the tree/git snapshots of an already-running stream and broadcast
// the resulting deltas. Used when the first full (tree/git) subscriber joins
// a stream that was seeded paths-only: its cached snapshots are empty/stale
// because every batch so far skipped scanning.
async fn refresh_tree_git_snapshots(
    state: &Arc<Mutex<WorkspaceStateCore>>,
    emitter: &EventEmitter,
    root_display: &str,
    root_canonical: &Path,
) {
    let refreshed_tree =
        match folders::get_file_tree(root_display.to_string(), Some(WORKSPACE_TREE_MAX_DEPTH))
            .await
        {
            Ok(tree) => Some(tree),
            Err(err) => {
                tracing::error!(
                    "[workspace-state-watch] upgrade tree refresh failed for {}: {}",
                    root_display, err
                );
                None
            }
        };
    let is_git = is_git_repo(root_canonical);
    let (refreshed_git, refreshed_nested) = if is_git {
        (collect_git_snapshot(root_display).await.ok(), None)
    } else {
        let (nested_repos, nested_entries, flattened) =
            collect_all_nested_repos_state(root_display, root_canonical).await;
        (Some(flattened), Some((nested_repos, nested_entries)))
    };

    let event = {
        let mut guard = match state.lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };

        let mut payload = Vec::new();
        if guard.is_git_repo != is_git {
            guard.is_git_repo = is_git;
        }
        if let Some(tree) = refreshed_tree {
            if tree != guard.tree_snapshot {
                payload.push(WorkspaceDelta::TreeReplace { nodes: tree });
            }
        }
        if let Some((nested_repos, nested_entries)) = refreshed_nested {
            guard.nested_git_entries = nested_entries;
            if nested_repos != guard.nested_repos {
                payload.push(WorkspaceDelta::NestedReposReplace {
                    repos: nested_repos,
                });
            }
        } else if !guard.nested_repos.is_empty() {
            guard.nested_git_entries.clear();
            payload.push(WorkspaceDelta::NestedReposReplace { repos: Vec::new() });
        }
        if let Some(git_snapshot) = refreshed_git {
            if git_snapshot != guard.git_snapshot {
                payload.push(WorkspaceDelta::GitReplace {
                    entries: git_snapshot,
                });
            }
        }
        if payload.is_empty() {
            return;
        }
        let kind = if payload
            .iter()
            .any(|delta| matches!(delta, WorkspaceDelta::TreeReplace { .. }))
        {
            "fs_delta".to_string()
        } else {
            "git_delta".to_string()
        };
        guard.append_event(kind, payload, false, Vec::new())
    };

    emit_event(emitter, "folder://workspace-state-event", event);
}

pub async fn start_workspace_state_stream_core(
    emitter: EventEmitter,
    root_path: String,
    wants_tree_git: bool,
) -> Result<WorkspaceSnapshotResponse, AppCommandError> {
    let root = PathBuf::from(&root_path);
    if !root.exists() || !root.is_dir() {
        return Err(AppCommandError::not_found("Folder does not exist"));
    }

    let (root_canonical, key) = canonicalize_watch_root(&root)?;

    // Existing stream: bump refcounts; the FIRST full subscriber on a
    // paths-seeded stream triggers a one-time tree/git snapshot refresh
    // (outside the registry lock) so its returned snapshot is fresh.
    let existing_upgrade = {
        let mut streams = WORKSPACE_STREAMS.lock().map_err(|_| {
            AppCommandError::task_execution_failed("Failed to lock workspace stream registry")
        })?;
        if let Some(entry) = streams.get_mut(&key) {
            entry.ref_count += 1;
            let became_full = wants_tree_git
                && entry.full_subscribers.fetch_add(1, Ordering::AcqRel) == 0;
            if !became_full {
                let snapshot = entry.state.lock().map_err(|_| {
                    AppCommandError::task_execution_failed(
                        "Failed to lock workspace state snapshot",
                    )
                })?;
                return Ok(snapshot.snapshot(None));
            }
            Some((Arc::clone(&entry.state), entry.root_display.clone()))
        } else {
            None
        }
    };

    if let Some((existing_state, root_display)) = existing_upgrade {
        refresh_tree_git_snapshots(&existing_state, &emitter, &root_display, &root_canonical)
            .await;
        let snapshot = existing_state.lock().map_err(|_| {
            AppCommandError::task_execution_failed("Failed to lock workspace state snapshot")
        })?;
        return Ok(snapshot.snapshot(None));
    }

    // Seeding scans are what make cold start expensive on big repos — a
    // paths-only stream (file-tab watching) skips them entirely and holds
    // empty tree/git snapshots until a full subscriber upgrades it.
    let initial_is_git_repo = is_git_repo(&root_canonical);
    let initial_discovered_nested = if initial_is_git_repo {
        Vec::new()
    } else {
        discover_direct_child_git_repos(Path::new(&root_path), &root_canonical)
    };
    // A linked worktree's mutable git metadata (index/HEAD in a private dir,
    // branch refs in the shared refs dir) lives OUTSIDE the working dir, so the
    // recursive root watch below never sees a commit / stage / checkout /
    // ref-move there. Resolve those external dirs now so we can add extra
    // watches and map their events back onto this root (see
    // `classify_watch_path`). Empty for a normal repo (already covered).
    let git_watch_dirs = if initial_is_git_repo {
        resolve_worktree_git_watch_dirs(&root_canonical)
    } else {
        resolve_nested_worktree_git_watch_dirs(&root_canonical, &initial_discovered_nested)
    };
    let initial_tree = if wants_tree_git {
        folders::get_file_tree(root_path.clone(), Some(WORKSPACE_TREE_MAX_DEPTH))
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let (initial_git, initial_nested_repos, initial_nested_entries) = if wants_tree_git {
        if initial_is_git_repo {
            (
                collect_git_snapshot(&root_path).await.unwrap_or_default(),
                Vec::new(),
                HashMap::new(),
            )
        } else if !initial_discovered_nested.is_empty() {
            let fallback_by_rel: HashMap<String, NestedGitRepo> = initial_discovered_nested
                .iter()
                .cloned()
                .map(|r| (r.rel_path.clone(), r))
                .collect();
            let batch = collect_nested_repos_batch(initial_discovered_nested).await;
            let mut summaries = Vec::with_capacity(batch.len());
            let mut entries_by_repo = HashMap::with_capacity(batch.len());
            for item in batch {
                let summary = item.summary.unwrap_or_else(|| {
                    let base = &fallback_by_rel[&item.rel_path];
                    WorkspaceNestedRepo {
                        rel_path: base.rel_path.clone(),
                        abs_path: base.abs_path.clone(),
                        name: base.name.clone(),
                        branch: None,
                        detached: false,
                        short_sha: None,
                        is_worktree: base.is_worktree,
                    }
                });
                entries_by_repo.insert(item.rel_path, item.entries.unwrap_or_default());
                summaries.push(summary);
            }
            let flattened = flatten_nested_git_entries(&entries_by_repo);
            (flattened, summaries, entries_by_repo)
        } else {
            (Vec::new(), Vec::new(), HashMap::new())
        }
    } else {
        (Vec::new(), Vec::new(), HashMap::new())
    };

    let state = Arc::new(Mutex::new(
        WorkspaceStateCore::new(
            root_path.clone(),
            initial_tree,
            initial_git,
            initial_is_git_repo,
        )
        .with_nested_repos(initial_nested_repos, initial_nested_entries),
    ));

    let (event_tx, event_rx) = mpsc::channel::<notify::Event>(WATCH_EVENT_CHANNEL_CAPACITY);
    let dropped_events = Arc::new(AtomicBool::new(false));
    let full_subscribers = Arc::new(AtomicUsize::new(usize::from(wants_tree_git)));

    let state_for_task = Arc::clone(&state);
    let emitter_for_task = emitter.clone();
    let root_display_for_task = root_path.clone();
    let root_canonical_for_task = root_canonical.clone();
    let git_watch_dirs_for_task = git_watch_dirs.clone();
    let dropped_events_for_task = Arc::clone(&dropped_events);
    let full_subscribers_for_task = Arc::clone(&full_subscribers);
    let mut task = Some(tokio::spawn(async move {
        run_workspace_watch_event_loop(
            event_rx,
            dropped_events_for_task,
            state_for_task,
            emitter_for_task,
            root_display_for_task,
            root_canonical_for_task,
            git_watch_dirs_for_task,
            full_subscribers_for_task,
        )
        .await;
    }));

    let root_display_for_error = root_path.clone();
    let root_canonical_for_error = root_canonical.clone();
    let dropped_events_for_callback = Arc::clone(&dropped_events);
    let mut watcher = Some(
        notify::recommended_watcher(
            move |result: Result<notify::Event, notify::Error>| match result {
                Ok(event) => match event_tx.try_send(event) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => {
                        dropped_events_for_callback.store(true, Ordering::Release);
                    }
                    Err(TrySendError::Closed(_)) => {}
                },
                Err(err) => {
                    tracing::error!(
                        "[workspace-state-watch] failed event for {}: {}",
                        root_display_for_error, err
                    );
                    // Changes may have been lost: search must not trust its
                    // event-maintained snapshot of this root.
                    crate::commands::workspace_file_search::watch_changed(
                        &root_canonical_for_error,
                        &HashSet::new(),
                        &HashSet::new(),
                        true,
                    );
                }
            },
        )
        .map_err(|e| {
            AppCommandError::io_error("Failed to create workspace state watcher")
                .with_detail(e.to_string())
        })?,
    );

    // Registering a recursive watch is blocking I/O: on Linux `notify`
    // walks the whole tree to add one inotify watch per directory, and
    // `watch()` waits for that walk to finish. On a large network mount
    // (SSHFS) that takes minutes or never ends, so it must not run on an
    // async worker — doing so starved the runtime and codeg-server stopped
    // accepting connections (issue #1292).
    let mut created_watcher = watcher
        .take()
        .ok_or_else(|| AppCommandError::task_execution_failed("Failed to create watcher"))?;
    let watch_root = root_canonical.clone();
    let watch_git_dirs = git_watch_dirs.clone();
    let watch_root_display = root_path.clone();
    let registered = tokio::task::spawn_blocking(move || {
        let watch_result = created_watcher.watch(&watch_root, RecursiveMode::Recursive);
        if watch_result.is_ok() {
            // Root watch is live; also watch the linked worktree's external
            // git metadata dirs (private index/HEAD + shared refs) so commit /
            // stage / checkout / ref-move refresh git status. Best-effort per
            // dir: a failure only loses that refresh path (working-tree edits
            // still update), so we log and keep the stream healthy rather
            // than degrading it. Cleanup rides on the watcher's Drop, which
            // unwatches every registered path — no separate bookkeeping
            // needed.
            for dir in &watch_git_dirs {
                if let Err(err) = created_watcher.watch(&dir.path, RecursiveMode::Recursive) {
                    tracing::info!(
                        "[workspace-state-watch] worktree git-dir watch failed for {} ({}): {}",
                        watch_root_display,
                        dir.path.display(),
                        err
                    );
                }
            }
        }
        (created_watcher, watch_result)
    })
    .await;
    let watch_result = match registered {
        Ok((created_watcher, watch_result)) => {
            watcher = Some(created_watcher);
            watch_result
        }
        Err(err) => {
            if let Some(created_task) = task.take() {
                created_task.abort();
            }
            return Err(AppCommandError::task_execution_failed(
                "Failed to register workspace watcher",
            )
            .with_detail(err.to_string()));
        }
    };

    if let Err(err) = watch_result {
        tracing::info!(
            "[workspace-state-watch] degraded (no realtime updates) for {}: {}",
            root_path, err
        );
        if let Some(mut created_watcher) = watcher.take() {
            let _ = created_watcher.unwatch(&root_canonical);
        }
        if let Some(created_task) = task.take() {
            created_task.abort();
        }
        if let Ok(mut guard) = state.lock() {
            guard.degraded = true;
        }
    }

    let (should_cleanup_new_stream, start_snapshot, lost_race_upgrade) = {
        let mut streams = WORKSPACE_STREAMS.lock().map_err(|_| {
            AppCommandError::task_execution_failed("Failed to lock workspace stream registry")
        })?;

        if let Some(entry) = streams.get_mut(&key) {
            // Lost an insert race. Fold this subscription into the winner —
            // including its full-subscriber count. If the winner was seeded
            // paths-only and WE are its first full subscriber, the same
            // upgrade contract as the fast path applies: refresh tree/git
            // (outside the lock, below) so this response carries fresh
            // snapshots instead of the winner's empty paths-only seed.
            entry.ref_count += 1;
            let became_full = wants_tree_git
                && entry.full_subscribers.fetch_add(1, Ordering::AcqRel) == 0;
            let upgrade = if became_full {
                Some((Arc::clone(&entry.state), entry.root_display.clone()))
            } else {
                None
            };
            let snapshot = entry.state.lock().map_err(|_| {
                AppCommandError::task_execution_failed("Failed to lock workspace state snapshot")
            })?;
            (true, snapshot.snapshot(None), upgrade)
        } else {
            let snapshot = state
                .lock()
                .map_err(|_| {
                    AppCommandError::task_execution_failed(
                        "Failed to lock workspace state snapshot",
                    )
                })?
                .snapshot(None);
            // Registered under the stream lock, after the watch is live, so
            // any walk that search starts from here on misses no event.
            let search_watch = watcher
                .is_some()
                .then(|| crate::commands::workspace_file_search::watch_started(&root_canonical));
            streams.insert(
                key,
                WorkspaceStreamEntry {
                    root_canonical: root_canonical.clone(),
                    root_display: root_path,
                    watcher: watcher.take(),
                    task: task.take(),
                    ref_count: 1,
                    full_subscribers: Arc::clone(&full_subscribers),
                    state: Arc::clone(&state),
                    search_watch,
                },
            );
            (false, snapshot, None)
        }
    };

    if should_cleanup_new_stream {
        if let Some(mut created_watcher) = watcher.take() {
            let _ = created_watcher.unwatch(&root_canonical);
        }
        if let Some(created_task) = task.take() {
            created_task.abort();
        }
    }

    if let Some((winner_state, winner_display)) = lost_race_upgrade {
        refresh_tree_git_snapshots(&winner_state, &emitter, &winner_display, &root_canonical)
            .await;
        let snapshot = winner_state
            .lock()
            .map_err(|_| {
                AppCommandError::task_execution_failed("Failed to lock workspace state snapshot")
            })?
            .snapshot(None);
        return Ok(snapshot);
    }

    Ok(start_snapshot)
}

pub async fn stop_workspace_state_stream_core(
    root_path: String,
    wants_tree_git: bool,
) -> Result<(), AppCommandError> {
    let root = PathBuf::from(&root_path);
    let key = canonicalize_watch_root(&root)
        .map(|(_, key)| key)
        .unwrap_or_else(|_| normalize_slash_path(&root));

    let mut streams = WORKSPACE_STREAMS.lock().map_err(|_| {
        AppCommandError::task_execution_failed("Failed to lock workspace stream registry")
    })?;

    let target_key = if streams.contains_key(&key) {
        Some(key)
    } else {
        streams.iter().find_map(|(candidate_key, entry)| {
            if entry.root_display == root_path {
                Some(candidate_key.clone())
            } else {
                None
            }
        })
    };

    let Some(target_key) = target_key else {
        return Ok(());
    };

    if let Some(entry) = streams.get_mut(&target_key) {
        // Floor at zero: a mismatched stop (e.g. a client that crashed
        // between start and stop bookkeeping) must not underflow and wedge
        // the stream in permanent full-scan mode.
        if wants_tree_git {
            let _ = entry.full_subscribers.try_update(
                Ordering::AcqRel,
                Ordering::Acquire,
                |count| count.checked_sub(1),
            );
        }
        if entry.ref_count > 1 {
            entry.ref_count -= 1;
            return Ok(());
        }
    }

    let mut removed_entry = streams.remove(&target_key);
    drop(streams);

    if let Some(mut entry) = removed_entry.take() {
        if let Some(token) = entry.search_watch.take() {
            crate::commands::workspace_file_search::watch_stopped(&entry.root_canonical, token);
        }
        if let Some(mut watcher) = entry.watcher.take() {
            let _ = watcher.unwatch(&entry.root_canonical);
            drop(watcher);
        }
        if let Some(task) = entry.task.take() {
            task.abort();
        }
    }

    Ok(())
}

pub async fn get_workspace_snapshot_core(
    root_path: String,
    since_seq: Option<u64>,
) -> Result<WorkspaceSnapshotResponse, AppCommandError> {
    let root = PathBuf::from(&root_path);
    let key = canonicalize_watch_root(&root)
        .map(|(_, key)| key)
        .unwrap_or_else(|_| normalize_slash_path(&root));

    let (state, root_display, root_canonical, full_subscribers) = {
        let streams = WORKSPACE_STREAMS.lock().map_err(|_| {
            AppCommandError::task_execution_failed("Failed to lock workspace stream registry")
        })?;

        let by_key = streams.get(&key).map(|entry| {
            (
                Arc::clone(&entry.state),
                entry.root_display.clone(),
                entry.root_canonical.clone(),
                Arc::clone(&entry.full_subscribers),
            )
        });
        if let Some(found) = by_key {
            found
        } else if let Some(found) = streams
            .values()
            .find(|entry| entry.root_display == root_path)
            .map(|entry| {
                (
                    Arc::clone(&entry.state),
                    entry.root_display.clone(),
                    entry.root_canonical.clone(),
                    Arc::clone(&entry.full_subscribers),
                )
            })
        {
            found
        } else {
            return Err(AppCommandError::not_found(
                "Workspace stream is not running for this root",
            ));
        }
    };

    // The frontend calls this endpoint after every write (delete / upload /
    // create / rename) via `fetchTree`. The FS watcher debounces 300ms after
    // each event, so the cached snapshots are reliably stale the moment we're
    // polled — and if a notify event is ever missed (macOS FSEvents drops
    // under load, SSE reconnects, host suspends/resumes), the cache stays stale
    // until the next unrelated FS change comes in. Re-scan disk here and
    // append deltas if either tree or git diverges, so the client request
    // itself catches up the state instead of waiting on the watcher.
    //
    // Paths-only streams skip the whole re-scan: nobody consumes tree/git
    // there, and a resync (e.g. the store re-acquiring within its shutdown
    // grace) must stay as cheap as the stream itself.
    let wants_tree_git = full_subscribers.load(Ordering::Acquire) > 0;
    let is_git = wants_tree_git && is_git_repo(&root_canonical);
    let (refreshed_tree, refreshed_git, refreshed_nested) = if wants_tree_git {
        let tree_fut =
            folders::get_file_tree(root_display.clone(), Some(WORKSPACE_TREE_MAX_DEPTH));
        let git_fut = async {
            if is_git {
                (collect_git_snapshot(&root_display).await.ok(), None)
            } else {
                let (nested_repos, nested_entries, flattened) =
                    collect_all_nested_repos_state(&root_display, &root_canonical).await;
                (Some(flattened), Some((nested_repos, nested_entries)))
            }
        };
        let (tree_result, (git_result, nested_result)) = tokio::join!(tree_fut, git_fut);
        (tree_result.ok(), git_result, nested_result)
    } else {
        (None, None, None)
    };

    let guard_snapshot = {
        let mut guard = state.lock().map_err(|_| {
            AppCommandError::task_execution_failed("Failed to lock workspace state snapshot")
        })?;

        let mut payload: Vec<WorkspaceDelta> = Vec::new();
        if let Some(tree) = refreshed_tree {
            if tree != guard.tree_snapshot {
                payload.push(WorkspaceDelta::TreeReplace { nodes: tree });
            }
        }
        if let Some((nested_repos, nested_entries)) = refreshed_nested {
            guard.nested_git_entries = nested_entries;
            if nested_repos != guard.nested_repos {
                payload.push(WorkspaceDelta::NestedReposReplace {
                    repos: nested_repos,
                });
            }
        } else if wants_tree_git && is_git && !guard.nested_repos.is_empty() {
            guard.nested_git_entries.clear();
            payload.push(WorkspaceDelta::NestedReposReplace { repos: Vec::new() });
        }
        if let Some(git) = refreshed_git {
            if git != guard.git_snapshot {
                payload.push(WorkspaceDelta::GitReplace { entries: git });
            }
        } else if wants_tree_git
            && !is_git
            && guard.nested_repos.is_empty()
            && !guard.git_snapshot.is_empty()
        {
            // .git vanished while we weren't watching — clear the stale entries
            // so the UI stops showing tracked files that no longer exist from
            // git's perspective.
            payload.push(WorkspaceDelta::GitReplace {
                entries: Vec::new(),
            });
        }

        let git_presence_changed = wants_tree_git && guard.is_git_repo != is_git;
        if git_presence_changed {
            guard.is_git_repo = is_git;
            if payload.is_empty() {
                payload.push(WorkspaceDelta::Meta {
                    reason: format!("is_git_repo_changed:{is_git}"),
                });
            }
        }

        if !payload.is_empty() {
            let kind = if payload
                .iter()
                .any(|delta| matches!(delta, WorkspaceDelta::TreeReplace { .. }))
            {
                "fs_delta".to_string()
            } else if payload.iter().any(|delta| {
                matches!(
                    delta,
                    WorkspaceDelta::GitReplace { .. } | WorkspaceDelta::NestedReposReplace { .. }
                )
            }) {
                "git_delta".to_string()
            } else {
                "meta".to_string()
            };
            guard.append_event(kind, payload, false, Vec::new());
        }

        guard.snapshot(since_seq)
    };

    Ok(guard_snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    // These tests assert against the state core (seq / recent events /
    // snapshots), not the transport, so the silent emitter suffices.
    fn test_emitter() -> EventEmitter {
        EventEmitter::Noop
    }

    fn batch_with_paths(paths: &[&str]) -> WatchEventBatch {
        let mut batch = WatchEventBatch::default();
        for path in paths {
            batch.changed_paths.insert((*path).to_string());
        }
        batch
    }

    #[tokio::test]
    async fn flush_watch_batch_paths_only_skips_scans_but_emits_changed_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("a.txt"), b"hello").expect("write file");
        let root_display = dir.path().to_string_lossy().to_string();

        let state = Arc::new(Mutex::new(WorkspaceStateCore::new(
            root_display.clone(),
            Vec::new(),
            Vec::new(),
            false,
        )));
        let full_subscribers = AtomicUsize::new(0);
        let batch = batch_with_paths(&["a.txt"]);

        flush_watch_batch(
            &state,
            &test_emitter(),
            &root_display,
            dir.path(),
            &full_subscribers,
            &batch,
        )
        .await;

        let guard = state.lock().expect("state lock");
        assert_eq!(guard.seq, 1, "changed_paths envelope must still be issued");
        let event = guard.recent_events.back().expect("recent event");
        assert_eq!(event.kind, "meta");
        assert_eq!(event.changed_paths, vec!["a.txt".to_string()]);
        assert!(matches!(
            event.payload.as_slice(),
            [WorkspaceDelta::Meta { .. }]
        ));
        // The load-bearing assertion: the on-disk file exists, but with no
        // full subscriber the tree walk never ran, so the snapshot stays
        // empty instead of picking it up.
        assert!(
            guard.tree_snapshot.is_empty(),
            "paths-only flush must not run the tree scan"
        );
    }

    #[tokio::test]
    async fn flush_watch_batch_with_full_subscriber_refreshes_tree() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("a.txt"), b"hello").expect("write file");
        let root_display = dir.path().to_string_lossy().to_string();

        let state = Arc::new(Mutex::new(WorkspaceStateCore::new(
            root_display.clone(),
            Vec::new(),
            Vec::new(),
            false,
        )));
        let full_subscribers = AtomicUsize::new(1);
        // A create event forces the tree-refresh path (kind != "modify").
        let mut batch = batch_with_paths(&["a.txt"]);
        batch.has_create = true;

        flush_watch_batch(
            &state,
            &test_emitter(),
            &root_display,
            dir.path(),
            &full_subscribers,
            &batch,
        )
        .await;

        let guard = state.lock().expect("state lock");
        assert!(
            !guard.tree_snapshot.is_empty(),
            "full mode must refresh the tree snapshot"
        );
        let event = guard.recent_events.back().expect("recent event");
        assert_eq!(event.changed_paths, vec!["a.txt".to_string()]);
        assert!(event
            .payload
            .iter()
            .any(|delta| matches!(delta, WorkspaceDelta::TreeReplace { .. })));
    }

    #[tokio::test]
    async fn flush_watch_batch_paths_only_overflow_still_emits_sweep_envelope() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root_display = dir.path().to_string_lossy().to_string();

        let state = Arc::new(Mutex::new(WorkspaceStateCore::new(
            root_display.clone(),
            Vec::new(),
            Vec::new(),
            false,
        )));
        let full_subscribers = AtomicUsize::new(0);
        let batch = WatchEventBatch {
            overflowed: true,
            ..Default::default()
        };

        flush_watch_batch(
            &state,
            &test_emitter(),
            &root_display,
            dir.path(),
            &full_subscribers,
            &batch,
        )
        .await;

        let guard = state.lock().expect("state lock");
        assert_eq!(guard.seq, 1);
        let event = guard.recent_events.back().expect("recent event");
        // Empty changed_paths = "cannot enumerate, sweep everything" for
        // tab-watching consumers; the envelope must not be swallowed.
        assert!(event.changed_paths.is_empty());
        assert!(matches!(
            event.payload.as_slice(),
            [WorkspaceDelta::Meta { .. }]
        ));
    }

    #[tokio::test]
    async fn start_stream_paths_then_full_returns_freshly_scanned_tree() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("a.txt"), b"hello").expect("write file");
        let root = dir.path().to_string_lossy().to_string();

        // Paths-only cold start: seeding scans are skipped entirely.
        let paths_snapshot =
            start_workspace_state_stream_core(test_emitter(), root.clone(), false)
                .await
                .expect("paths start");
        assert!(
            paths_snapshot.tree_snapshot.unwrap_or_default().is_empty(),
            "paths-only seed must not scan the tree"
        );

        // First full subscriber: the upgrade contract guarantees a freshly
        // scanned tree in the start response (not the empty paths seed).
        let full_snapshot =
            start_workspace_state_stream_core(test_emitter(), root.clone(), true)
                .await
                .expect("full start");
        assert!(
            !full_snapshot.tree_snapshot.unwrap_or_default().is_empty(),
            "first full subscriber must receive a refreshed tree snapshot"
        );

        stop_workspace_state_stream_core(root.clone(), true)
            .await
            .expect("stop full");
        stop_workspace_state_stream_core(root, false)
            .await
            .expect("stop paths");
    }

    #[test]
    fn workspace_state_core_seq_is_monotonic() {
        let mut core =
            WorkspaceStateCore::new("/tmp/repo".to_string(), Vec::new(), Vec::new(), false);

        let e1 = core.append_event(
            "meta".to_string(),
            vec![WorkspaceDelta::Meta {
                reason: "boot".to_string(),
            }],
            false,
            Vec::new(),
        );

        let e2 = core.append_event(
            "meta".to_string(),
            vec![WorkspaceDelta::Meta {
                reason: "tick".to_string(),
            }],
            false,
            Vec::new(),
        );

        assert!(e2.seq > e1.seq);
    }

    #[test]
    fn workspace_state_core_snapshot_incremental_when_since_available() {
        let mut core =
            WorkspaceStateCore::new("/tmp/repo".to_string(), Vec::new(), Vec::new(), false);

        let e1 = core.append_event(
            "meta".to_string(),
            vec![WorkspaceDelta::Meta {
                reason: "a".to_string(),
            }],
            false,
            Vec::new(),
        );

        core.append_event(
            "meta".to_string(),
            vec![WorkspaceDelta::Meta {
                reason: "b".to_string(),
            }],
            false,
            Vec::new(),
        );

        let snapshot = core.snapshot(Some(e1.seq));
        assert!(!snapshot.full);
        assert_eq!(snapshot.deltas.len(), 1);
        assert!(snapshot.tree_snapshot.is_none());
        assert!(snapshot.git_snapshot.is_none());
    }

    #[test]
    fn workspace_state_core_snapshot_full_when_since_too_old() {
        let mut core =
            WorkspaceStateCore::new("/tmp/repo".to_string(), Vec::new(), Vec::new(), false);
        core.recent_capacity = 1;

        core.append_event(
            "meta".to_string(),
            vec![WorkspaceDelta::Meta {
                reason: "a".to_string(),
            }],
            false,
            Vec::new(),
        );
        core.append_event(
            "meta".to_string(),
            vec![WorkspaceDelta::Meta {
                reason: "b".to_string(),
            }],
            false,
            Vec::new(),
        );

        let snapshot = core.snapshot(Some(0));
        assert!(snapshot.full);
        assert!(snapshot.tree_snapshot.is_some());
        assert!(snapshot.git_snapshot.is_some());
    }

    #[test]
    fn workspace_state_core_same_kind_replace_is_compressed() {
        let mut core =
            WorkspaceStateCore::new("/tmp/repo".to_string(), Vec::new(), Vec::new(), false);

        let e1 = core.append_event(
            "git_delta".to_string(),
            vec![WorkspaceDelta::GitReplace {
                entries: vec![WorkspaceGitEntry {
                    path: "a.txt".to_string(),
                    status: "M".to_string(),
                    additions: 1,
                    deletions: 0,
                }],
            }],
            false,
            vec!["a.txt".to_string()],
        );

        let e2 = core.append_event(
            "meta".to_string(),
            vec![WorkspaceDelta::Meta {
                reason: "tick".to_string(),
            }],
            false,
            Vec::new(),
        );

        core.append_event(
            "git_delta".to_string(),
            vec![WorkspaceDelta::GitReplace { entries: vec![] }],
            false,
            vec!["a.txt".to_string()],
        );

        let snapshot = core.snapshot(Some(0));
        assert!(!snapshot.full);
        assert_eq!(snapshot.deltas.len(), 3);

        let first = snapshot
            .deltas
            .iter()
            .find(|d| d.seq == e1.seq)
            .expect("e1 still present");
        assert!(
            first.payload.is_empty(),
            "older GitReplace payload should be dropped after compression"
        );
        assert_eq!(first.changed_paths, vec!["a.txt".to_string()]);

        let meta = snapshot
            .deltas
            .iter()
            .find(|d| d.seq == e2.seq)
            .expect("meta still present");
        assert_eq!(meta.payload.len(), 1);
    }

    #[test]
    fn workspace_state_core_tree_replace_compresses_older_tree_but_keeps_git() {
        let mut core =
            WorkspaceStateCore::new("/tmp/repo".to_string(), Vec::new(), Vec::new(), false);

        core.append_event(
            "fs_delta".to_string(),
            vec![WorkspaceDelta::TreeReplace { nodes: Vec::new() }],
            false,
            Vec::new(),
        );
        let git_event = core.append_event(
            "git_delta".to_string(),
            vec![WorkspaceDelta::GitReplace {
                entries: vec![WorkspaceGitEntry {
                    path: "b.txt".to_string(),
                    status: "??".to_string(),
                    additions: 0,
                    deletions: 0,
                }],
            }],
            false,
            Vec::new(),
        );
        core.append_event(
            "fs_delta".to_string(),
            vec![WorkspaceDelta::TreeReplace { nodes: Vec::new() }],
            false,
            Vec::new(),
        );

        let snapshot = core.snapshot(Some(0));
        assert!(!snapshot.full);
        assert_eq!(snapshot.deltas.len(), 3);

        let git_slot = snapshot
            .deltas
            .iter()
            .find(|d| d.seq == git_event.seq)
            .expect("git delta still present");
        assert!(matches!(
            git_slot.payload.as_slice(),
            [WorkspaceDelta::GitReplace { .. }]
        ));
    }

    #[test]
    fn batch_separates_structural_paths_from_content_edits() {
        let root = PathBuf::from("/repo");
        let mut batch = WatchEventBatch::default();
        let event =
            |kind: EventKind, path: &str| notify::Event::new(kind).add_path(root.join(path));
        batch.ingest_event(
            &root,
            &[],
            event(
                EventKind::Modify(ModifyKind::Data(notify::event::DataChange::Content)),
                "edited.ts",
            ),
        );
        batch.ingest_event(
            &root,
            &[],
            event(
                EventKind::Modify(ModifyKind::Metadata(notify::event::MetadataKind::Any)),
                "chmod.ts",
            ),
        );
        batch.ingest_event(
            &root,
            &[],
            event(EventKind::Create(notify::event::CreateKind::File), "new.ts"),
        );
        batch.ingest_event(
            &root,
            &[],
            event(
                EventKind::Modify(ModifyKind::Name(notify::event::RenameMode::Any)),
                "renamed.ts",
            ),
        );
        batch.ingest_event(
            &root,
            &[],
            event(EventKind::Remove(notify::event::RemoveKind::Any), "gone.ts"),
        );
        // Backends that cannot tell what changed count as structural.
        batch.ingest_event(
            &root,
            &[],
            event(EventKind::Modify(ModifyKind::Any), "any.ts"),
        );
        let mut structural: Vec<_> = batch.structural_paths.iter().cloned().collect();
        structural.sort();
        assert_eq!(structural, ["any.ts", "gone.ts", "new.ts", "renamed.ts"]);
        assert_eq!(batch.changed_paths.len(), 6);
        batch.clear();
        assert!(batch.structural_paths.is_empty());
    }

    #[test]
    fn os_rescan_notices_overflow_the_batch() {
        let root = PathBuf::from("/repo");
        let mut batch = WatchEventBatch::default();
        batch.ingest_event(
            &root,
            &[],
            notify::Event::new(EventKind::Create(notify::event::CreateKind::File))
                .add_path(root.join("a.ts")),
        );
        batch.ingest_event(
            &root,
            &[],
            notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan),
        );
        assert!(batch.overflowed);
        assert!(batch.changed_paths.is_empty() && batch.structural_paths.is_empty());
    }

    // ── Linked-worktree git-status watch coverage ───────────────────────────

    fn modify_event(path: PathBuf) -> notify::Event {
        notify::Event::new(EventKind::Modify(notify::event::ModifyKind::Any)).add_path(path)
    }

    fn private_dir(path: &str) -> GitWatchDir {
        GitWatchDir {
            path: PathBuf::from(path),
            logical_base: ".git".to_string(),
        }
    }

    fn common_refs_dir(path: &str) -> GitWatchDir {
        GitWatchDir {
            path: PathBuf::from(path),
            logical_base: ".git/refs".to_string(),
        }
    }

    /// Build a fake linked-worktree layout under `root`, returning
    /// `(worktree_working_dir, private_git_dir, common_refs_dir)` (all
    /// canonicalized). Mirrors real git: `<wt>/.git` is a FILE pointing at the
    /// private dir, which carries a `commondir` file pointing at the shared
    /// `.git`.
    fn make_worktree_layout(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let common = root.join("main/.git");
        std::fs::create_dir_all(common.join("refs/heads")).expect("common refs");
        let private = common.join("worktrees/wt");
        std::fs::create_dir_all(&private).expect("private dir");
        // `../..` from `<common>/worktrees/wt` resolves back to `<common>`.
        std::fs::write(private.join("commondir"), "../..\n").expect("commondir");

        let worktree = root.join("wt");
        std::fs::create_dir_all(&worktree).expect("worktree dir");
        let private_canon = std::fs::canonicalize(&private).expect("canon private");
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", private_canon.display()),
        )
        .expect("gitdir pointer");

        (
            std::fs::canonicalize(&worktree).expect("canon worktree"),
            private_canon,
            std::fs::canonicalize(common.join("refs")).expect("canon common refs"),
        )
    }

    #[test]
    fn resolve_worktree_git_watch_dirs_returns_private_and_common_refs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize root");
        let (worktree, private, common_refs) = make_worktree_layout(&root);

        let dirs = resolve_worktree_git_watch_dirs(&worktree);
        assert_eq!(
            dirs,
            vec![
                GitWatchDir {
                    path: private,
                    logical_base: ".git".to_string(),
                },
                GitWatchDir {
                    path: common_refs,
                    logical_base: ".git/refs".to_string(),
                },
            ]
        );
    }

    #[test]
    fn nested_dot_git_paths_apply_allowlist_and_filter_objects() {
        let root = Path::new("/tmp/parent");
        assert!(!is_ignored_watch_path(
            Path::new("/tmp/parent/codeg/.git/HEAD"),
            root
        ));
        assert!(!is_ignored_watch_path(
            Path::new("/tmp/parent/codeg/.git/index"),
            root
        ));
        assert!(!is_ignored_watch_path(
            Path::new("/tmp/parent/codeg/.git/refs/heads/main"),
            root
        ));
        assert!(is_ignored_watch_path(
            Path::new("/tmp/parent/codeg/.git/objects/ab/cdef"),
            root
        ));
        assert!(is_ignored_watch_path(
            Path::new("/tmp/parent/codeg/.git/logs/HEAD"),
            root
        ));
        assert!(is_ignored_watch_path(
            Path::new("/tmp/parent/codeg/.git/index.lock"),
            root
        ));
    }

    #[test]
    fn group_changed_paths_routes_by_direct_child_repo() {
        let paths = vec![
            "codeg/src/app.tsx".to_string(),
            "codeg/.git/HEAD".to_string(),
            "pi-oneapi/README.md".to_string(),
            "root-file.txt".to_string(),
        ];
        let grouped = group_changed_paths_by_direct_child(&paths);
        assert_eq!(
            grouped.get("codeg").cloned().unwrap_or_default(),
            vec!["src/app.tsx".to_string(), ".git/HEAD".to_string()]
        );
        assert_eq!(
            grouped.get("pi-oneapi").cloned().unwrap_or_default(),
            vec!["README.md".to_string()]
        );
        assert!(!grouped.contains_key("root-file.txt"));
    }

    #[test]
    fn resolve_worktree_git_watch_dirs_is_empty_for_normal_repo() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize root");
        // A normal repo: `.git` is a directory, already covered by the root watch.
        std::fs::create_dir_all(root.join(".git")).expect("create .git dir");
        assert!(resolve_worktree_git_watch_dirs(&root).is_empty());
    }

    #[test]
    fn resolve_worktree_git_watch_dirs_is_empty_without_dot_git() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = std::fs::canonicalize(dir.path()).expect("canonicalize root");
        assert!(resolve_worktree_git_watch_dirs(&root).is_empty());
    }

    #[test]
    fn resolve_worktree_git_watch_dirs_excludes_submodule() {
        // A submodule's `.git` file points at a full repo dir with NO
        // `commondir` marker (and its own `objects/`), so it must be excluded to
        // avoid recursively watching an object store.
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
        let submodule = std::fs::canonicalize(&submodule).expect("canon submodule");

        assert!(resolve_worktree_git_watch_dirs(&submodule).is_empty());
    }

    #[test]
    fn classify_watch_path_maps_private_metadata_to_synthetic_dot_git() {
        let root = Path::new("/ws/wt");
        let dirs = [private_dir("/ws/main/.git/worktrees/wt")];
        let git_dir = &dirs[0].path;

        // Metadata that changes on commit/stage/reset → refresh-worthy.
        for name in ["index", "HEAD", "ORIG_HEAD"] {
            assert_eq!(
                classify_watch_path(&git_dir.join(name), root, &dirs),
                Some(format!(".git/{name}")),
                "{name} should map to a synthetic .git path"
            );
        }
    }

    #[test]
    fn classify_watch_path_maps_common_ref_move_to_synthetic_refs() {
        // A bare `update-ref` / `reset --soft` moves the current branch ref in
        // the SHARED refs dir without touching the private dir — must refresh.
        let root = Path::new("/ws/wt");
        let dirs = [
            private_dir("/ws/main/.git/worktrees/wt"),
            common_refs_dir("/ws/main/.git/refs"),
        ];
        assert_eq!(
            classify_watch_path(Path::new("/ws/main/.git/refs/heads/feature"), root, &dirs),
            Some(".git/refs/heads/feature".to_string())
        );
        // Tags don't affect working-tree status → filtered (same as normal repo).
        assert_eq!(
            classify_watch_path(Path::new("/ws/main/.git/refs/tags/v1"), root, &dirs),
            None
        );
    }

    #[test]
    fn classify_watch_path_drops_irrelevant_worktree_git_dir_events() {
        let root = Path::new("/ws/wt");
        let dirs = [private_dir("/ws/main/.git/worktrees/wt")];
        let git_dir = &dirs[0].path;

        // Lock churn and reflog are noise — must not trigger a refresh.
        for rel in ["index.lock", "logs/HEAD", "COMMIT_EDITMSG"] {
            assert_eq!(
                classify_watch_path(&git_dir.join(rel), root, &dirs),
                None,
                "{rel} should be filtered out"
            );
        }
    }

    #[test]
    fn classify_watch_path_working_tree_edit_stays_relative() {
        let root = Path::new("/ws/wt");
        let dirs = [private_dir("/ws/main/.git/worktrees/wt")];
        assert_eq!(
            classify_watch_path(&root.join("src/app.rs"), root, &dirs),
            Some("src/app.rs".to_string())
        );
    }

    #[test]
    fn classify_watch_path_ignores_paths_outside_all_roots() {
        let root = Path::new("/ws/wt");
        let dirs = [private_dir("/ws/main/.git/worktrees/wt")];
        let git_dir = &dirs[0].path;
        assert_eq!(
            classify_watch_path(Path::new("/somewhere/else/x.rs"), root, &dirs),
            None
        );
        // With no watch dirs, an external `.git` metadata path is not mapped.
        assert_eq!(classify_watch_path(&git_dir.join("index"), root, &[]), None);
    }

    #[test]
    fn ingest_worktree_git_event_records_synthetic_index_path() {
        let root = Path::new("/ws/wt");
        let dirs = [private_dir("/ws/main/.git/worktrees/wt")];
        let git_dir = &dirs[0].path;
        let mut batch = WatchEventBatch::default();
        batch.ingest_event(root, &dirs, modify_event(git_dir.join("index")));
        assert!(batch.changed_paths.contains(".git/index"));
        // `.git/index` is git-metadata → drives a git-status refresh, exactly
        // like a normal repo's in-tree `.git/index`.
        assert!(is_git_metadata_rel_path(".git/index"));
    }

    /// Git with a fixed identity and no user config, like the work-task git
    /// tests: the fixture must mean the same to this helper and to the code
    /// under test.
    fn git_run(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        if args.first() == Some(&"init") {
            git_run(dir, &["config", "core.autocrlf", "false"]);
        }
    }

    #[test]
    fn normalize_numstat_path_reads_the_new_side_of_a_rename() {
        assert_eq!(normalize_numstat_path("src/main.rs"), "src/main.rs");
        assert_eq!(normalize_numstat_path("old.rs => new.rs"), "new.rs");
        assert_eq!(
            normalize_numstat_path("src/{old => new}/main.rs"),
            "src/new/main.rs"
        );
        assert_eq!(
            normalize_numstat_path("src/{ => sub}/main.rs"),
            "src/sub/main.rs"
        );
        // Moved up a directory: git leaves the new side empty.
        assert_eq!(
            normalize_numstat_path("src/{sub => }/main.rs"),
            "src/main.rs"
        );
    }

    /// The Git panel finds a file's counts under the path `git status` gave
    /// it, so numstat has to spell that path the same way. By default git
    /// prints a non-ASCII path C-quoted and octal-escaped, and such a file
    /// showed no counts at all.
    #[tokio::test]
    async fn collect_git_snapshot_counts_a_non_ascii_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let path = root.to_str().expect("utf-8 path");
        git_run(root, &["init", "-q", "-b", "main"]);
        // Git's default, set repo-local so the git the code under test runs
        // reads it too: a developer's global `core.quotePath=false` must not
        // hide the bug.
        git_run(root, &["config", "core.quotePath", "true"]);
        std::fs::create_dir(root.join("docs")).expect("mkdir");
        std::fs::write(root.join("docs").join("需求.md"), "one\n").expect("write");
        std::fs::write(root.join("plain.txt"), "one\n").expect("write");
        git_run(root, &["add", "-A"]);
        git_run(root, &["commit", "-q", "-m", "base"]);

        std::fs::write(root.join("docs").join("需求.md"), "one\ntwo\n").expect("write");
        std::fs::write(root.join("plain.txt"), "one\ntwo\n").expect("write");

        let entries = collect_git_snapshot(path).await.expect("git snapshot");
        let modified = |file: &str| WorkspaceGitEntry {
            path: file.to_string(),
            status: "M".to_string(),
            additions: 1,
            deletions: 0,
        };
        assert_eq!(
            entries,
            vec![modified("docs/需求.md"), modified("plain.txt")]
        );
    }

    /// A staged rename is counted under its new path, which `git status` and
    /// numstat each write their own way: status quotes a side with a space in
    /// it (`"d/old name.txt" -> "d/new name.txt"`), numstat factors the shared
    /// part out into braces (`d/{old name.txt => new name.txt}`) and keeps both
    /// slashes around a side a move up a directory empties
    /// (`docs/{sub => }/moved.txt`), and by default both octal-escape a
    /// non-ASCII name.
    #[tokio::test]
    async fn collect_git_snapshot_counts_a_staged_rename() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let path = root.to_str().expect("utf-8 path");
        git_run(root, &["init", "-q", "-b", "main"]);
        // Git's defaults, repo-local so the git the code under test runs reads
        // them too, whatever the developer's global config says.
        git_run(root, &["config", "core.quotePath", "true"]);
        git_run(root, &["config", "diff.renames", "true"]);
        git_run(root, &["config", "status.renames", "true"]);
        std::fs::create_dir_all(root.join("docs").join("sub")).expect("mkdir");
        std::fs::create_dir(root.join("d")).expect("mkdir");
        let five = "1\n2\n3\n4\n5\n";
        std::fs::write(root.join("docs/sub/moved.txt"), five).expect("write");
        std::fs::write(root.join("d/old name.txt"), five).expect("write");
        std::fs::write(root.join("d/旧.txt"), five).expect("write");
        git_run(root, &["add", "-A"]);
        git_run(root, &["commit", "-q", "-m", "base"]);

        for (from, to) in [
            ("docs/sub/moved.txt", "docs/moved.txt"),
            ("d/old name.txt", "d/new name.txt"),
            ("d/旧.txt", "d/新.txt"),
        ] {
            git_run(root, &["mv", from, to]);
            std::fs::write(root.join(to), format!("{five}6\n")).expect("write");
        }
        git_run(root, &["add", "-A"]);

        let entries = collect_git_snapshot(path).await.expect("git snapshot");
        let renamed = |file: &str| WorkspaceGitEntry {
            path: file.to_string(),
            status: "R".to_string(),
            additions: 1,
            deletions: 0,
        };
        assert_eq!(
            entries,
            vec![
                renamed("d/new name.txt"),
                renamed("d/新.txt"),
                renamed("docs/moved.txt"),
            ]
        );
    }
}
