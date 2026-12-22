use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Find the git repository root from current directory
/// Handles both main repo and worktrees correctly
/// Returns Err with special message if in deleted worktree
pub fn find_repo_root() -> Result<PathBuf> {
    // Get the git common dir (always points to main repo's .git)
    let output = Command::new("git")
        .args(["rev-parse", "--git-common-dir"])
        .output()
        .context("Failed to execute git")?;

    if !output.status.success() {
        // Check if we're in an orphaned worktree directory (deleted but shell still there)
        if let Some(repo_root) = detect_orphaned_worktree() {
            bail!("ORPHANED_WORKTREE:{}", repo_root.display());
        }
        bail!("Not in a git repository");
    }

    let git_common = String::from_utf8(output.stdout)
        .context("Invalid UTF-8 in git output")?
        .trim()
        .to_string();

    // git_common is like "/repo/.git" or ".git" - get parent
    let git_common_path = PathBuf::from(&git_common);
    let git_common_abs = if git_common_path.is_absolute() {
        git_common_path
    } else {
        std::env::current_dir()?
            .join(&git_common_path)
            .canonicalize()?
    };

    // Parent of .git is repo root
    git_common_abs
        .parent()
        .map(|p| p.to_path_buf())
        .ok_or_else(|| anyhow::anyhow!("Invalid git directory structure"))
}

/// Detect if we're in an orphaned worktree (directory deleted but shell still there)
/// Returns the main repo path if detected
fn detect_orphaned_worktree() -> Option<PathBuf> {
    // Try current_dir first, but fall back to PWD env var
    // (PWD works even if the directory has been deleted, since shell keeps it)
    let cwd_str = if let Ok(cwd) = std::env::current_dir() {
        cwd.to_string_lossy().to_string()
    } else {
        // Fall back to PWD environment variable
        // This is set by the shell and persists even if the directory is deleted
        std::env::var("PWD").ok()?
    };

    repo_root_above(Path::new(&cwd_str))
}

/// Walk up from `path` to the nearest directory holding a grove database.
///
/// `path` itself may no longer exist. Worktrees can live anywhere under the
/// repo (`.wt/<id>`, legacy `.git/wt/<id>`, a configured dir), so the database
/// is the one marker that identifies the repo regardless of layout.
fn repo_root_above(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .find(|dir| dir.join(".git/wt/grove.db").is_file())
        .map(Path::to_path_buf)
}

/// Get the default branch name (main or master)
pub fn default_branch(repo_root: &Path) -> Result<String> {
    // Check for main first, then master
    for branch in ["main", "master"] {
        let output = Command::new("git")
            .args(["rev-parse", "--verify", &format!("refs/heads/{}", branch)])
            .current_dir(repo_root)
            .output()?;

        if output.status.success() {
            return Ok(branch.to_string());
        }
    }

    // Fall back to getting the default branch from remote
    let output = Command::new("git")
        .args(["symbolic-ref", "refs/remotes/origin/HEAD"])
        .current_dir(repo_root)
        .output()?;

    if output.status.success() {
        let refname = String::from_utf8(output.stdout)?.trim().to_string();
        if let Some(branch) = refname.strip_prefix("refs/remotes/origin/") {
            return Ok(branch.to_string());
        }
    }

    bail!("Could not determine main branch")
}

/// Check if a branch exists
pub fn branch_exists(repo_root: &Path, branch: &str) -> Result<bool> {
    let output = Command::new("git")
        .args(["rev-parse", "--verify", &format!("refs/heads/{}", branch)])
        .current_dir(repo_root)
        .output()?;

    Ok(output.status.success())
}

/// Get the upstream tracking branch for a local branch (e.g., "origin/import")
/// Returns the local branch name it tracks (e.g., "import") if it's a local branch
pub fn upstream_branch(repo_root: &Path, branch: &str) -> Option<String> {
    let output = Command::new("git")
        .args([
            "rev-parse",
            "--abbrev-ref",
            &format!("{}@{{upstream}}", branch),
        ])
        .current_dir(repo_root)
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let upstream = String::from_utf8_lossy(&output.stdout).trim().to_string();

    // If it's a remote tracking branch like "origin/import", extract just the branch name
    // and check if a local branch with that name exists
    if let Some(branch_name) = upstream.strip_prefix("origin/") {
        // Check if a local branch exists with this name
        if branch_exists(repo_root, branch_name).unwrap_or(false) {
            return Some(branch_name.to_string());
        }
    }

    // Return the full upstream ref
    Some(upstream)
}

/// Create a git worktree with new branch
pub fn worktree_add(repo_root: &Path, path: &Path, branch: &str, base: &str) -> Result<()> {
    let output = Command::new("git")
        .args([
            "worktree",
            "add",
            "-b",
            branch,
            path.to_str().unwrap(),
            base,
        ])
        .current_dir(repo_root)
        .output()
        .context("Failed to execute git worktree add")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git worktree add failed: {}", stderr.trim());
    }

    Ok(())
}

/// Remove a git worktree
pub fn worktree_remove(repo_root: &Path, path: &Path, force: bool) -> Result<()> {
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(path.to_str().unwrap());

    let output = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output()
        .context("Failed to execute git worktree remove")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git worktree remove failed: {}", stderr.trim());
    }

    Ok(())
}

/// Delete a branch
pub fn branch_delete(repo_root: &Path, branch: &str, force: bool) -> Result<()> {
    let flag = if force { "-D" } else { "-d" };
    let output = Command::new("git")
        .args(["branch", flag, branch])
        .current_dir(repo_root)
        .output()
        .context("Failed to execute git branch delete")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        // Friendlier message for "not fully merged" error
        if stderr.contains("not fully merged") {
            bail!(
                "Branch '{}' not fully merged. Use 'grove rm --force {}' to remove anyway.",
                branch,
                branch
            );
        }
        bail!("git branch delete failed: {}", stderr.trim());
    }

    Ok(())
}

/// Check if a branch is merged into another branch.
/// Works for all merge strategies: fast-forward, merge commit, squash, and rebase.
/// Compares what merging would produce vs current target tree.
pub fn is_branch_merged(repo_root: &Path, branch: &str, into: &str) -> Result<bool> {
    // Compute what tree merging branch into target would produce
    let merge_tree = Command::new("git")
        .args(["merge-tree", "--write-tree", into, branch])
        .current_dir(repo_root)
        .output()
        .context("Failed to execute git merge-tree")?;

    if !merge_tree.status.success() {
        // Merge conflict or branch doesn't exist — not cleanly merged
        return Ok(false);
    }

    let merge_result = String::from_utf8_lossy(&merge_tree.stdout)
        .trim()
        .to_string();

    // Get target's current tree
    let target_tree = Command::new("git")
        .args(["rev-parse", &format!("{}^{{tree}}", into)])
        .current_dir(repo_root)
        .output()
        .context("Failed to execute git rev-parse")?;

    if !target_tree.status.success() {
        return Ok(false);
    }

    let target_result = String::from_utf8_lossy(&target_tree.stdout)
        .trim()
        .to_string();

    // If merging would produce the same tree as target, branch is already merged
    Ok(merge_result == target_result)
}

/// Generated lockfiles are regenerated on every merge, so a squash commit
/// never reproduces the branch's version byte-for-byte. Excluded when
/// comparing diffs.
const LOCKFILES: &[&str] = &[
    "Cargo.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lock",
    "bun.lockb",
    "poetry.lock",
    "uv.lock",
    "Pipfile.lock",
    "Gemfile.lock",
    "composer.lock",
    "go.sum",
    "flake.lock",
    "mise.lock",
];

fn lockfile_excludes() -> Vec<String> {
    let mut v = vec![".".to_string()];
    v.extend(LOCKFILES.iter().map(|f| format!(":(exclude,glob)**/{}", f)));
    v
}

/// Stable patch-id of `git diff <a> <b>` (or of a commit's own diff when `b`
/// is None, using `a` as the commit), ignoring lockfiles. None when the diff
/// is empty or git fails.
fn patch_id(repo_root: &Path, a: &str, b: &str) -> Option<String> {
    let mut args = vec![
        "diff".to_string(),
        "--no-ext-diff".into(),
        a.into(),
        b.into(),
        "--".into(),
    ];
    args.extend(lockfile_excludes());
    let diff = Command::new("git")
        .args(&args)
        .current_dir(repo_root)
        .output()
        .ok()?;
    if !diff.status.success() || diff.stdout.is_empty() {
        return None;
    }
    use std::io::Write;
    let mut child = Command::new("git")
        .args(["patch-id", "--stable"])
        .current_dir(repo_root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(&diff.stdout).ok()?;
    let out = child.wait_with_output().ok()?;
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .map(str::to_string)
}

/// Maximum target commits inspected when looking for a squash commit.
const SQUASH_SCAN_LIMIT: usize = 500;

/// Find a single commit on `into` (after the merge-base) whose diff equals the
/// branch's combined diff, i.e. a squash merge. Lockfiles are ignored. This
/// compares *changes*, not final file contents, so it still works after
/// `into` has diverged further. Returns the commit sha.
pub fn find_squash_commit(repo_root: &Path, branch: &str, into: &str) -> Option<String> {
    let base = git_out(repo_root, &["merge-base", into, branch]);
    if base.is_empty() || base.starts_with('(') {
        return None;
    }
    let want = patch_id(repo_root, &base, branch)?;
    let range = format!("{}..{}", base, into);
    let limit = format!("--max-count={}", SQUASH_SCAN_LIMIT);
    let log = git_out(
        repo_root,
        &["log", "--no-merges", "--format=%H", &limit, &range],
    );
    if log.starts_with('(') {
        return None;
    }
    log.lines().find_map(|c| {
        let parent = format!("{}^", c);
        (patch_id(repo_root, &parent, c).as_deref() == Some(want.as_str())).then(|| c.to_string())
    })
}

fn git_out(repo_root: &Path, args: &[&str]) -> String {
    match Command::new("git")
        .args(args)
        .current_dir(repo_root)
        .output()
    {
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if !err.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&err);
            }
            if !o.status.success() {
                format!("(exit {}) {}", o.status.code().unwrap_or(-1), text)
            } else {
                text
            }
        }
        Err(e) => format!("(failed to run git: {})", e),
    }
}

/// Human-readable account of why `is_branch_merged(branch, into)` answers
/// the way it does. Only used for `--debug`; never affects behavior.
pub fn explain_merged(repo_root: &Path, branch: &str, into: &str) -> Vec<String> {
    let mut out = Vec::new();
    let sha = |r: &str| git_out(repo_root, &["rev-parse", "--short", r]);
    let tree = |r: &str| git_out(repo_root, &["rev-parse", &format!("{}^{{tree}}", r)]);
    out.push(format!(
        "branch {} = {}, tree {}",
        branch,
        sha(branch),
        tree(branch)
    ));
    out.push(format!(
        "target {} = {}, tree {}",
        into,
        sha(into),
        tree(into)
    ));
    out.push(format!(
        "merge-base: {}",
        git_out(repo_root, &["merge-base", into, branch])
    ));
    out.push(format!(
        "ahead/behind (target...branch, left=only in target, right=only in branch): {}",
        git_out(
            repo_root,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("{}...{}", into, branch)
            ]
        )
    ));

    // The actual check: simulate the merge and compare trees.
    let mt = Command::new("git")
        .args(["merge-tree", "--write-tree", "--name-only", into, branch])
        .current_dir(repo_root)
        .output();
    match mt {
        Ok(o) if o.status.success() => {
            let t = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let target_tree = tree(into);
            if t == target_tree {
                out.push("merge-tree: clean, result tree == target tree => MERGED".into());
            } else {
                out.push(format!(
                    "merge-tree: clean, but result tree {} != target tree {} => branch has changes target lacks",
                    t, target_tree
                ));
                out.push(format!(
                    "files differing (target..merge result):\n{}",
                    git_out(repo_root, &["diff", "--stat", into, &t])
                ));
            }
        }
        Ok(o) => {
            out.push(format!(
                "merge-tree: exit {} => treated as NOT merged (conflict or error). Output:\n{}{}",
                o.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&o.stdout).trim(),
                String::from_utf8_lossy(&o.stderr).trim()
            ));
            out.push(
                "note: a squash/rebase merge followed by further target changes to the same files commonly conflicts here even though the work is merged"
                    .into(),
            );
        }
        Err(e) => out.push(format!("merge-tree failed to run: {}", e)),
    }

    match find_squash_commit(repo_root, branch, into) {
        Some(c) => out.push(format!(
            "squash detection: commit {} on {} has the same diff as {}'s changes since the merge-base (lockfiles ignored) => MERGED",
            c, into, branch
        )),
        None => out.push(format!(
            "squash detection: no single commit on {} reproduces {}'s combined diff (lockfiles ignored) => not squash-merged",
            into, branch
        )),
    }

    // Informational only: patch-equivalence view (not used by the decision).
    let cherry = git_out(repo_root, &["cherry", into, branch]);
    let plus = cherry.lines().filter(|l| l.starts_with('+')).count();
    let minus = cherry.lines().filter(|l| l.starts_with('-')).count();
    out.push(format!(
        "git cherry (informational, not used): {} commit(s) patch-equivalent in target (-), {} not (+)",
        minus, plus
    ));
    out
}

/// Pull latest changes
pub fn pull(repo_root: &Path) -> Result<()> {
    let output = Command::new("git")
        .args(["pull"])
        .current_dir(repo_root)
        .output()
        .context("Failed to execute git pull")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git pull failed: {}", stderr.trim());
    }

    Ok(())
}

/// Fetch all remotes
pub fn fetch_all(repo_root: &Path) -> Result<()> {
    let output = Command::new("git")
        .args(["fetch", "--all", "--prune"])
        .current_dir(repo_root)
        .output()
        .context("Failed to execute git fetch --all")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git fetch --all failed: {}", stderr.trim());
    }

    Ok(())
}

/// Prune stale worktree references
pub fn worktree_prune(repo_root: &Path) -> Result<()> {
    let output = Command::new("git")
        .args(["worktree", "prune"])
        .current_dir(repo_root)
        .output()
        .context("Failed to execute git worktree prune")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git worktree prune failed: {}", stderr.trim());
    }

    Ok(())
}

/// Check worktree status
/// Returns (has_modified, has_untracked)
pub fn worktree_status(worktree_path: &Path) -> Result<(bool, bool)> {
    let output = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(worktree_path)
        .output()
        .context("Failed to execute git status")?;

    if !output.status.success() {
        bail!("git status failed");
    }

    let mut has_modified = false;
    let mut has_untracked = false;

    for line in String::from_utf8_lossy(&output.stdout).lines() {
        if line.starts_with("??") {
            has_untracked = true;
        } else if !line.is_empty() {
            has_modified = true;
        }
    }

    Ok((has_modified, has_untracked))
}

/// Get ahead/behind counts for a branch, and the ref they were measured
/// against.
///
/// Returns (ahead, behind, base). The comparison ref is not obvious from the call site: an upstream tracking
/// branch wins if one exists, otherwise `compare_to` (a parent branch for
/// nested worktrees, the default branch for top-level ones). Bare counts are
/// ambiguous without it, so porcelain output reports the base.
pub fn ahead_behind_against(
    worktree_path: &Path,
    branch: &str,
    compare_to: Option<&str>,
) -> Result<(u32, u32, Option<String>)> {
    // First try upstream tracking branch
    let upstream = Command::new("git")
        .args([
            "rev-parse",
            "--abbrev-ref",
            &format!("{}@{{upstream}}", branch),
        ])
        .current_dir(worktree_path)
        .output()
        .context("Failed to get upstream")?;

    let compare_ref = if upstream.status.success() {
        String::from_utf8_lossy(&upstream.stdout).trim().to_string()
    } else if let Some(parent) = compare_to {
        parent.to_string()
    } else {
        return Ok((0, 0, None)); // Nothing to compare to
    };

    let output = Command::new("git")
        .args([
            "rev-list",
            "--left-right",
            "--count",
            &format!("{}...{}", branch, compare_ref),
        ])
        .current_dir(worktree_path)
        .output()
        .context("Failed to get ahead/behind")?;

    if !output.status.success() {
        return Ok((0, 0, Some(compare_ref)));
    }

    let counts = String::from_utf8_lossy(&output.stdout);
    let parts: Vec<&str> = counts.split_whitespace().collect();

    if parts.len() == 2 {
        let ahead = parts[0].parse().unwrap_or(0);
        let behind = parts[1].parse().unwrap_or(0);
        Ok((ahead, behind, Some(compare_ref)))
    } else {
        Ok((0, 0, Some(compare_ref)))
    }
}

/// Append `pattern` to `.git/info/exclude` unless it is already there.
/// Returns true if the file was changed.
pub fn ensure_excluded(repo_root: &Path, pattern: &str) -> Result<bool> {
    let path = repo_root.join(".git/info/exclude");
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    if existing.lines().any(|l| l.trim() == pattern) {
        return Ok(false);
    }

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut content = existing;
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str(pattern);
    content.push('\n');
    std::fs::write(&path, content)
        .with_context(|| format!("Failed to update {}", path.display()))?;
    Ok(true)
}

/// Whether `rev` names a commit (local branch, remote-tracking ref, sha...)
pub fn rev_exists(repo_root: &Path, rev: &str) -> bool {
    Command::new("git")
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{}^{{commit}}", rev),
        ])
        .current_dir(repo_root)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Whether `ancestor` is reachable from `descendant`
pub fn is_ancestor(repo_root: &Path, ancestor: &str, descendant: &str) -> bool {
    Command::new("git")
        .args(["merge-base", "--is-ancestor", ancestor, descendant])
        .current_dir(repo_root)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// The branch `branch` was created from, per its reflog (`branch: Created
/// from X`). Reflogs are local and expire, so this is a best-effort fallback
/// for worktrees created before grove recorded their base.
pub fn reflog_created_from(repo_root: &Path, branch: &str) -> Option<String> {
    let output = Command::new("git")
        .args([
            "reflog",
            "show",
            "--format=%gs",
            &format!("refs/heads/{}", branch),
        ])
        .current_dir(repo_root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let from = text
        .lines()
        .last()?
        .strip_prefix("branch: Created from ")?
        .trim()
        .to_string();
    // `git worktree add -b x` with no start point records "HEAD"
    (from != "HEAD").then_some(from)
}

/// The branch checked out in `dir`, or None when detached
pub fn current_branch(dir: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["symbolic-ref", "--quiet", "--short", "HEAD"])
        .current_dir(dir)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Whether a merge is in progress in the worktree at `dir`
pub fn merge_in_progress(dir: &Path) -> bool {
    Command::new("git")
        .args(["rev-parse", "-q", "--verify", "MERGE_HEAD"])
        .current_dir(dir)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Run `git merge --no-ff -m <message> <source>` in `dir`.
///
/// git's own output is shown on stderr (null in porcelain mode): stdout is
/// reserved for records and for the `__grove_cd:` line the shell wrapper
/// looks for.
pub fn merge_no_ff(dir: &Path, source: &str, message: &str) -> Result<bool> {
    use std::os::fd::AsFd;
    use std::process::Stdio;

    let stdout = if crate::porcelain::enabled() {
        Stdio::null()
    } else {
        Stdio::from(std::io::stderr().as_fd().try_clone_to_owned()?)
    };

    let status = Command::new("git")
        .args(["merge", "--no-ff", "-m", message, source])
        .current_dir(dir)
        .stdout(stdout)
        .status()
        .context("Failed to execute git merge")?;
    Ok(status.success())
}

/// Ensure worktrees can find hooks from the main repo.
/// Sets core.hooksPath if not already configured and hooks directory exists.
/// Returns true if hooksPath was configured.
pub fn ensure_hooks_path(repo_root: &Path) -> Result<bool> {
    // Check if core.hooksPath is already set
    let output = Command::new("git")
        .args(["config", "core.hooksPath"])
        .current_dir(repo_root)
        .output()
        .context("Failed to check core.hooksPath")?;

    // If already set, nothing to do
    if output.status.success() && !output.stdout.is_empty() {
        return Ok(false);
    }

    // Get the common git directory (where hooks live)
    let output = Command::new("git")
        .args(["rev-parse", "--git-common-dir"])
        .current_dir(repo_root)
        .output()
        .context("Failed to get git common dir")?;

    if !output.status.success() {
        return Ok(false);
    }

    let common_dir_str = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let common_dir = if Path::new(&common_dir_str).is_absolute() {
        PathBuf::from(&common_dir_str)
    } else {
        repo_root.join(&common_dir_str)
    };
    let hooks_dir = common_dir.join("hooks");

    // Only set if hooks directory exists
    if !hooks_dir.is_dir() {
        return Ok(false);
    }

    // Set core.hooksPath
    let status = Command::new("git")
        .args([
            "config",
            "core.hooksPath",
            hooks_dir.to_str().unwrap_or_default(),
        ])
        .current_dir(repo_root)
        .status()
        .context("Failed to set core.hooksPath")?;

    Ok(status.success())
}

/// Info about a git worktree
#[derive(Debug)]
pub struct GitWorktree {
    pub path: PathBuf,
    pub branch: Option<String>,
}

/// List all git worktrees
pub fn worktree_list(repo_root: &Path) -> Result<Vec<GitWorktree>> {
    let output = Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .current_dir(repo_root)
        .output()
        .context("Failed to execute git worktree list")?;

    if !output.status.success() {
        bail!("git worktree list failed");
    }

    let stdout = String::from_utf8(output.stdout)?;
    let mut worktrees = Vec::new();
    let mut current_path: Option<PathBuf> = None;
    let mut current_branch: Option<String> = None;

    for line in stdout.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            // Save previous worktree if exists
            if let Some(path) = current_path.take() {
                worktrees.push(GitWorktree {
                    path,
                    branch: current_branch.take(),
                });
            }
            current_path = Some(PathBuf::from(path));
            current_branch = None;
        } else if let Some(branch_ref) = line.strip_prefix("branch ") {
            // Extract branch name from refs/heads/name
            current_branch = branch_ref.strip_prefix("refs/heads/").map(String::from);
        }
        // Empty line marks end of a worktree entry
        else if line.is_empty()
            && let Some(path) = current_path.take()
        {
            worktrees.push(GitWorktree {
                path,
                branch: current_branch.take(),
            });
        }
    }

    // Don't forget the last one
    if let Some(path) = current_path {
        worktrees.push(GitWorktree {
            path,
            branch: current_branch,
        });
    }

    Ok(worktrees)
}

/// Check if fzf is available
pub fn has_fzf() -> bool {
    Command::new("fzf")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Run fzf with given choices, return selected item
pub fn fzf_select(choices: &[String], prompt: &str) -> Result<Option<String>> {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new("fzf")
        .args([
            "--prompt", prompt,
            "--height", "40%",
            "--reverse",
            "--border", "rounded",
            "--border-label", " 🌳 Grove ",
            "--color", "fg:-1,bg:-1,hl:cyan,fg+:white,bg+:-1,hl+:cyan:bold,info:yellow,prompt:green,pointer:magenta,marker:magenta,border:dim",
            "--pointer", "▶",
            "--marker", "●",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .context("Failed to spawn fzf")?;

    // Write choices to fzf stdin
    if let Some(mut stdin) = child.stdin.take() {
        for choice in choices {
            writeln!(stdin, "{}", choice)?;
        }
    }

    let output = child.wait_with_output()?;

    if output.status.success() {
        let selection = String::from_utf8(output.stdout)?.trim().to_string();
        if selection.is_empty() {
            Ok(None)
        } else {
            Ok(Some(selection))
        }
    } else {
        Ok(None) // User cancelled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_repo_root_above_finds_grove_repo_for_any_layout() {
        use tempfile::TempDir;
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/wt")).unwrap();
        std::fs::write(root.join(".git/wt/grove.db"), "").unwrap();

        // Neither directory exists: the shell is stuck in a deleted worktree
        assert_eq!(
            repo_root_above(&root.join(".wt/3/src")),
            Some(root.to_path_buf())
        );
        assert_eq!(
            repo_root_above(&root.join(".git/wt/3")),
            Some(root.to_path_buf())
        );
        assert_eq!(repo_root_above(Path::new("/nonexistent/x/y")), None);
    }

    #[test]
    fn test_ensure_excluded_is_idempotent() {
        use tempfile::TempDir;
        let dir = TempDir::new().unwrap();
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir.path())
            .output()
            .unwrap();

        assert!(ensure_excluded(dir.path(), "/.wt/").unwrap());
        assert!(!ensure_excluded(dir.path(), "/.wt/").unwrap());
        let content = std::fs::read_to_string(dir.path().join(".git/info/exclude")).unwrap();
        assert_eq!(content.lines().filter(|l| *l == "/.wt/").count(), 1);
        assert!(content.ends_with('\n'));
    }

    #[test]
    fn test_ensure_hooks_path_sets_when_hooks_exist() {
        use std::process::Command;
        use tempfile::TempDir;

        // Create a temp git repo
        let dir = TempDir::new().unwrap();
        Command::new("git")
            .args(["init"])
            .current_dir(dir.path())
            .output()
            .unwrap();

        // Create hooks directory with a sample hook
        let hooks_dir = dir.path().join(".git/hooks");
        std::fs::create_dir_all(&hooks_dir).unwrap();
        std::fs::write(hooks_dir.join("pre-commit"), "#!/bin/sh\nexit 0").unwrap();

        // Ensure no hooksPath is set initially
        Command::new("git")
            .args(["config", "--unset", "core.hooksPath"])
            .current_dir(dir.path())
            .output()
            .ok();

        // Should configure hooksPath
        let result = ensure_hooks_path(dir.path()).unwrap();
        assert!(result, "Should have configured hooksPath");

        // Verify it was set
        let output = Command::new("git")
            .args(["config", "core.hooksPath"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(output.status.success());
        let hooks_path = String::from_utf8_lossy(&output.stdout);
        assert!(hooks_path.trim().ends_with("/hooks"));
    }

    #[test]
    fn test_ensure_hooks_path_skips_when_already_set() {
        use std::process::Command;
        use tempfile::TempDir;

        // Create a temp git repo
        let dir = TempDir::new().unwrap();
        Command::new("git")
            .args(["init"])
            .current_dir(dir.path())
            .output()
            .unwrap();

        // Set hooksPath to a custom value
        Command::new("git")
            .args(["config", "core.hooksPath", "/custom/hooks"])
            .current_dir(dir.path())
            .output()
            .unwrap();

        // Should not change existing hooksPath
        let result = ensure_hooks_path(dir.path()).unwrap();
        assert!(!result, "Should not have changed existing hooksPath");

        // Verify it's still the custom value
        let output = Command::new("git")
            .args(["config", "core.hooksPath"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        let hooks_path = String::from_utf8_lossy(&output.stdout);
        assert_eq!(hooks_path.trim(), "/custom/hooks");
    }

    #[test]
    fn test_ensure_hooks_path_skips_when_no_hooks_dir() {
        use std::process::Command;
        use tempfile::TempDir;

        // Create a temp git repo
        let dir = TempDir::new().unwrap();
        Command::new("git")
            .args(["init"])
            .current_dir(dir.path())
            .output()
            .unwrap();

        // Remove hooks directory
        let hooks_dir = dir.path().join(".git/hooks");
        if hooks_dir.exists() {
            std::fs::remove_dir_all(&hooks_dir).unwrap();
        }

        // Should not configure hooksPath when no hooks dir
        let result = ensure_hooks_path(dir.path()).unwrap();
        assert!(!result, "Should not configure when no hooks directory");
    }
}
