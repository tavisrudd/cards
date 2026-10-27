//! Small Git plumbing boundary: no checkout or index changes are implicit.
//! Repository identity is resolved once and reused by command-scoped consumers.
use anyhow::{Context, Result, bail};
use std::{
    io::{Read, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Variables that select a repository, worktree, index, object store or ref
/// namespace other than the one named by `-C`. A caller's environment (a Git
/// hook, `git rebase --exec`, a shell with `GIT_DIR` exported) must never
/// redirect `c` away from the checkout it discovered. `GIT_CEILING_DIRECTORIES`
/// and `GIT_DISCOVERY_ACROSS_FILESYSTEM` are kept: they can only stop
/// discovery, never select another repository, and are user policy.
pub const REPOSITORY_ENVIRONMENT: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_PREFIX",
    "GIT_NAMESPACE",
];

/// Every Git child is spawned here, isolated from inherited repository selection.
fn git_command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    for name in REPOSITORY_ENVIRONMENT {
        command.env_remove(name);
    }
    command.arg("-C").arg(root).args(args);
    command
}

/// Bounded query execution for providers and linked-excerpt lookups.
/// The ordinary CLI plumbing path avoids these collector threads; callers with
/// a shared deadline pass only the budget remaining for this operation.
pub fn command_timeout(
    root: &Path,
    args: &[&str],
    input: Option<&[u8]>,
    timeout: Duration,
) -> Result<std::process::Output> {
    let deadline = Instant::now() + timeout;
    let mut command = git_command(root, args);
    command
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command.spawn().context("launch bounded Git query")?;
    let stdout = child.stdout.take().context("Git stdout")?;
    let stderr = child.stderr.take().context("Git stderr")?;
    let stdout_reader = std::thread::spawn(move || read_stream(stdout));
    let stderr_reader = std::thread::spawn(move || read_stream(stderr));
    let writer = if let Some(input) = input {
        let bytes = input.to_vec();
        let mut stdin = child.stdin.take().context("Git stdin")?;
        Some(std::thread::spawn(move || stdin.write_all(&bytes)))
    } else {
        None
    };
    let mut expired = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            expired = true;
            // SAFETY: CommandExt created a process group led by this live child.
            // Negating its positive PID addresses only that group. No pointers
            // are passed, and the child is reaped immediately afterward.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            break child.wait()?;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    let stdout = stdout_reader
        .join()
        .map_err(|_| anyhow::anyhow!("Git stdout reader failed"))??;
    let stderr = stderr_reader
        .join()
        .map_err(|_| anyhow::anyhow!("Git stderr reader failed"))??;
    if let Some(writer) = writer {
        let result = writer
            .join()
            .map_err(|_| anyhow::anyhow!("Git stdin writer failed"))?;
        if !expired {
            result?;
        }
    }
    if expired {
        bail!(
            "Git query exceeded its {:.3}s deadline",
            timeout.as_secs_f64()
        );
    }
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

fn read_stream(mut stream: impl Read) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[derive(Debug, Clone)]
pub struct GitRepo {
    pub root: PathBuf,
    pub primary: PathBuf,
    pub common: PathBuf,
}

pub fn command(root: &Path, args: &[&str], input: Option<&[u8]>) -> Result<std::process::Output> {
    let mut cmd = git_command(root, args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().context("launch git")?;
    if let Some(bytes) = input {
        child.stdin.take().context("git stdin")?.write_all(bytes)?;
    }
    Ok(child.wait_with_output()?)
}
pub fn run(root: &Path, args: &[&str]) -> Result<String> {
    checked(command(root, args, None)?)
}
pub fn checked(output: std::process::Output) -> Result<String> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        // Quiet queries such as `symbolic-ref --quiet` fail without a message.
        if stderr.trim().is_empty() {
            bail!("git exited with {} and no message", output.status);
        }
        bail!("{}", stderr.trim());
    }
    Ok(String::from_utf8(output.stdout)?)
}
impl GitRepo {
    pub fn run_timeout(&self, args: &[&str], timeout: Duration) -> Result<String> {
        checked(command_timeout(&self.root, args, None, timeout)?)
    }
    pub fn discover(path: &Path) -> Result<Option<Self>> {
        Self::discover_with_deadline(path, None)
    }
    pub fn discover_deadline(path: &Path, deadline: Instant) -> Result<Option<Self>> {
        Self::discover_with_deadline(path, Some(deadline))
    }
    fn discover_with_deadline(path: &Path, deadline: Option<Instant>) -> Result<Option<Self>> {
        let path = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        if !path.ancestors().any(|p| p.join(".git").exists()) {
            return Ok(None);
        }
        let out = query(
            path,
            &["rev-parse", "--show-toplevel", "--git-common-dir"],
            deadline,
        )?;
        if !out.status.success() {
            return Ok(None);
        }
        let text = String::from_utf8(out.stdout)?;
        let mut lines = text.lines();
        let root = PathBuf::from(lines.next().context("missing git root")?).canonicalize()?;
        let common = PathBuf::from(lines.next().context("missing common git directory")?);
        let common = if common.is_absolute() {
            common
        } else {
            path.join(common)
        }
        .canonicalize()?;
        let list = checked(query(path, &["worktree", "list", "--porcelain"], deadline)?)?;
        let primary = PathBuf::from(
            list.lines()
                .next()
                .and_then(|s| s.strip_prefix("worktree "))
                .context("missing primary checkout")?,
        )
        .canonicalize()?;
        Ok(Some(Self {
            root,
            primary,
            common,
        }))
    }
    pub fn try_run_deadline(&self, args: &[&str], deadline: Instant) -> Result<Option<String>> {
        let output = query(&self.root, args, Some(deadline))?;
        Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned()))
    }
    pub fn run(&self, args: &[&str]) -> Result<String> {
        run(&self.root, args)
    }
    pub fn try_run(&self, args: &[&str]) -> Result<Option<String>> {
        let o = command(&self.root, args, None)?;
        Ok(o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).into_owned()))
    }
    /// The branch name checked out in the primary checkout, read from its
    /// HEAD symbolic ref; None while that checkout is detached.
    pub fn primary_branch(&self) -> Result<Option<String>> {
        let output = command(&self.primary, &["symbolic-ref", "--quiet", "HEAD"], None)?;
        if !output.status.success() {
            return Ok(None);
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim()
            .strip_prefix("refs/heads/")
            .filter(|name| !name.is_empty())
            .map(str::to_owned))
    }
    pub fn run_input(&self, args: &[&str], bytes: &[u8]) -> Result<String> {
        checked(command(&self.root, args, Some(bytes))?)
    }
}

fn query(root: &Path, args: &[&str], deadline: Option<Instant>) -> Result<std::process::Output> {
    match deadline {
        None => command(root, args, None),
        Some(deadline) => {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .context("Git query deadline expired")?;
            command_timeout(root, args, None, remaining)
        }
    }
}
