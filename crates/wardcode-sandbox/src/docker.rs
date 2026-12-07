//! Docker implementation of [`Sandbox`] using the `docker` command-line program.

use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::{
    BoxFuture, ExecResult, Mode, Role, Sandbox, SandboxConfig, SandboxError, all_container_names, can_write,
    container_name, exec_args, network_name, run_args, stop_args, validate_rel_path,
};
use crate::screen::{
    LookRequest, SCREEN_DOCKERFILE, SCREEN_IMAGE, Screenshot, look_script, parse_look_output, screen_container_name,
    screen_run_args,
};

/// Maximum characters of command output kept (the rest is cut to protect the model context).
pub const MAX_OUTPUT: usize = 20_000;

/// Check that the Docker engine answers.
pub async fn docker_available() -> Result<(), SandboxError> {
    let out = Command::new("docker")
        .args(["version", "--format", "{{.Server.Version}}"])
        .output()
        .await
        .map_err(|e| SandboxError::DockerUnavailable(e.to_string()))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(SandboxError::DockerUnavailable(String::from_utf8_lossy(&out.stderr).trim().to_string()))
    }
}

/// Cut text to `max` characters, noting how much was removed.
pub fn truncate(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max).collect();
    format!("{kept}\n…[{} more characters cut]", count - max)
}

async fn docker(args: &[String]) -> Result<std::process::Output, SandboxError> {
    Command::new("docker")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| SandboxError::DockerUnavailable(e.to_string()))
}

async fn docker_ok(args: &[String]) -> Result<String, SandboxError> {
    let out = docker(args).await?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        Err(SandboxError::Docker(String::from_utf8_lossy(&out.stderr).trim().to_string()))
    }
}

/// A project's three containers.
pub struct DockerSandbox {
    cfg: SandboxConfig,
    timeout: Duration,
}

impl DockerSandbox {
    pub fn new(cfg: SandboxConfig, timeout: Duration) -> Self {
        Self { cfg, timeout }
    }

    pub fn config(&self) -> &SandboxConfig {
        &self.cfg
    }

    /// Create the network (Maximum mode) and the three containers.
    /// Existing containers of this project are reused.
    pub async fn start(&self) -> Result<(), SandboxError> {
        std::fs::create_dir_all(self.cfg.project_dir.join(crate::SECURITY_DIR))?;
        if let Some(home) = &self.cfg.home_dir {
            std::fs::create_dir_all(home)?;
        }
        if self.cfg.mode == Mode::Maximum {
            let net = network_name(&self.cfg.slug);
            let exists = docker(&["network".into(), "inspect".into(), net.clone()]).await?;
            if !exists.status.success() {
                docker_ok(&["network".into(), "create".into(), net]).await?;
            }
        }
        for role in Role::ALL {
            let name = container_name(&self.cfg.slug, role);
            let state = docker(&[
                "inspect".into(),
                "-f".into(),
                "{{.State.Running}}".into(),
                name.clone(),
            ])
            .await?;
            if state.status.success() {
                // Made again when it is out of date: an older WardCode made it, or a rules
                // file was added after it was made (not mounted read-only yet).
                let stale = !self.is_current_version(&name).await?
                    || (role == Role::Worker && !self.has_read_only_files(&name).await?);
                if stale {
                    docker_ok(&["rm".into(), "-f".into(), name]).await?;
                    docker_ok(&run_args(&self.cfg, role)).await?;
                    continue;
                }
                if String::from_utf8_lossy(&state.stdout).trim() != "true" {
                    docker_ok(&["start".into(), name]).await?;
                }
                continue;
            }
            docker_ok(&run_args(&self.cfg, role)).await?;
        }
        Ok(())
    }

    /// Whether the container was made by this version of the container setup.
    async fn is_current_version(&self, name: &str) -> Result<bool, SandboxError> {
        let out = docker(&[
            "inspect".into(),
            "-f".into(),
            "{{index .Config.Labels \"wardcode.version\"}}".into(),
            name.into(),
        ])
        .await?;
        Ok(String::from_utf8_lossy(&out.stdout).trim() == crate::CONTAINER_VERSION)
    }

    /// Whether the container already has every `read_only_files` mount.
    async fn has_read_only_files(&self, name: &str) -> Result<bool, SandboxError> {
        if self.cfg.read_only_files.is_empty() {
            return Ok(true);
        }
        let out = docker(&[
            "inspect".into(),
            "-f".into(),
            "{{range .Mounts}}{{.Destination}};{{end}}".into(),
            name.into(),
        ])
        .await?;
        let mounts = String::from_utf8_lossy(&out.stdout).to_string();
        Ok(self.cfg.read_only_files.iter().all(|f| mounts.split(';').any(|m| m == format!("{}/{f}", crate::WORKSPACE))))
    }

    /// Remove the containers and network (user command, P-13).
    pub async fn remove(&self) -> Result<(), SandboxError> {
        for role in Role::ALL {
            let _ = docker(&["rm".into(), "-f".into(), container_name(&self.cfg.slug, role)]).await?;
        }
        let _ = docker(&["rm".into(), "-f".into(), screen_container_name(&self.cfg.slug)]).await?;
        if self.cfg.mode == Mode::Maximum {
            let _ = docker(&["network".into(), "rm".into(), network_name(&self.cfg.slug)]).await?;
        }
        Ok(())
    }

    /// The screen container, made on the first `look`: its image is built once (a few
    /// minutes: Chromium is big), the container is reused while it is current.
    async fn ensure_screen(&self) -> Result<String, SandboxError> {
        if !docker(&["image".into(), "inspect".into(), SCREEN_IMAGE.into()]).await?.status.success() {
            let mut child = Command::new("docker")
                .args(["build", "-q", "-t", SCREEN_IMAGE, "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| SandboxError::DockerUnavailable(e.to_string()))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(SCREEN_DOCKERFILE.as_bytes()).await?;
            }
            let out = child.wait_with_output().await?;
            if !out.status.success() {
                return Err(SandboxError::Docker(format!(
                    "building the screen image failed: {}",
                    truncate(String::from_utf8_lossy(&out.stderr).trim(), 500)
                )));
            }
        }
        let name = screen_container_name(&self.cfg.slug);
        let state = docker(&["inspect".into(), "-f".into(), "{{.State.Running}}".into(), name.clone()]).await?;
        if state.status.success() && self.is_current_version(&name).await? {
            if String::from_utf8_lossy(&state.stdout).trim() != "true" {
                docker_ok(&["start".into(), name.clone()]).await?;
            }
        } else {
            let _ = docker(&["rm".into(), "-f".into(), name.clone()]).await?;
            docker_ok(&screen_run_args(&self.cfg)).await?;
        }
        Ok(name)
    }

    async fn look_at(&self, req: &LookRequest) -> Result<Screenshot, SandboxError> {
        let script = look_script(req)?;
        let name = self.ensure_screen().await?;
        let child = Command::new("docker")
            .args(exec_args(&name, &script))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| SandboxError::DockerUnavailable(e.to_string()))?;
        // The full output: the screenshot is far longer than MAX_OUTPUT.
        let out = tokio::time::timeout(self.timeout, child.wait_with_output())
            .await
            .map_err(|_| SandboxError::Docker(format!("look timed out after {} s", self.timeout.as_secs())))??;
        parse_look_output(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr))
    }

    async fn run(&self, role: Role, command: &str) -> Result<ExecResult, SandboxError> {
        let args = exec_args(&container_name(&self.cfg.slug, role), command);
        let child = Command::new("docker")
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| SandboxError::DockerUnavailable(e.to_string()))?;
        match tokio::time::timeout(self.timeout, child.wait_with_output()).await {
            Ok(out) => {
                let out = out?;
                Ok(ExecResult {
                    exit_code: out.status.code().unwrap_or(-1),
                    stdout: truncate(&String::from_utf8_lossy(&out.stdout), MAX_OUTPUT),
                    stderr: truncate(&String::from_utf8_lossy(&out.stderr), MAX_OUTPUT),
                    timed_out: false,
                })
            }
            Err(_) => Ok(ExecResult {
                exit_code: -1,
                stdout: String::new(),
                stderr: format!("command timed out after {} s", self.timeout.as_secs()),
                timed_out: true,
            }),
        }
    }

    async fn write(&self, role: Role, path: &str, content: &str) -> Result<(), SandboxError> {
        let path = validate_rel_path(path)?;
        if !can_write(role, &path) {
            return Err(SandboxError::Forbidden { role: role.id(), path });
        }
        let mut child = Command::new("docker")
            .args([
                "exec",
                "-i",
                "-w",
                crate::WORKSPACE,
                &container_name(&self.cfg.slug, role),
                "sh",
                "-c",
                "mkdir -p \"$(dirname \"$1\")\" && cat > \"$1\"",
                "sh",
                &path,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| SandboxError::DockerUnavailable(e.to_string()))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(content.as_bytes()).await?;
        }
        let out = child.wait_with_output().await?;
        if out.status.success() {
            Ok(())
        } else {
            Err(SandboxError::Docker(String::from_utf8_lossy(&out.stderr).trim().to_string()))
        }
    }

    async fn read(&self, role: Role, path: &str) -> Result<String, SandboxError> {
        let path = validate_rel_path(path)?;
        let r = self.run(role, &format!("cat -- '{}'", path.replace('\'', "'\\''"))).await?;
        if r.success() {
            Ok(r.stdout)
        } else {
            Err(SandboxError::Docker(r.stderr.trim().to_string()))
        }
    }

    async fn list(&self, role: Role) -> Result<Vec<String>, SandboxError> {
        let r = self
            .run(
                role,
                "find . \\( -name .git -o -name node_modules -o -name target \\) -prune -o -type f -print | sed 's|^\\./||' | sort | head -n 500",
            )
            .await?;
        if !r.success() {
            return Err(SandboxError::Docker(r.stderr.trim().to_string()));
        }
        Ok(r.stdout.lines().filter(|l| !l.is_empty()).map(String::from).collect())
    }
}

impl Sandbox for DockerSandbox {
    fn exec(&self, role: Role, command: &str) -> BoxFuture<'_, Result<ExecResult, SandboxError>> {
        let command = command.to_string();
        Box::pin(async move { self.run(role, &command).await })
    }
    fn read_file(&self, role: Role, path: &str) -> BoxFuture<'_, Result<String, SandboxError>> {
        let path = path.to_string();
        Box::pin(async move { self.read(role, &path).await })
    }
    fn write_file(
        &self,
        role: Role,
        path: &str,
        content: &str,
    ) -> BoxFuture<'_, Result<(), SandboxError>> {
        let (path, content) = (path.to_string(), content.to_string());
        Box::pin(async move { self.write(role, &path, &content).await })
    }
    fn list_files(&self, role: Role) -> BoxFuture<'_, Result<Vec<String>, SandboxError>> {
        Box::pin(async move { self.list(role).await })
    }
    fn look(&self, req: &LookRequest) -> BoxFuture<'_, Result<Screenshot, SandboxError>> {
        let req = req.clone();
        Box::pin(async move { self.look_at(&req).await })
    }
    /// D-089: stopped, not removed. A stopped container keeps its filesystem — the
    /// pytest the Worker installed, the node_modules it built — and `start` finds it
    /// by name and starts it again, so `/resume` goes on where the run stopped.
    /// The network is left alone: it costs nothing and creating it is idempotent.
    fn stop(&self) -> BoxFuture<'_, Result<(), SandboxError>> {
        Box::pin(async move {
            for name in all_container_names(&self.cfg.slug) {
                // A container that is not there, or already stopped, is not a problem:
                // the run is over either way and nothing is waiting on this answer.
                let _ = docker(&stop_args(&name)).await;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::truncate;

    #[test]
    fn truncate_keeps_short_text() {
        assert_eq!(truncate("abc", 5), "abc");
    }

    #[test]
    fn truncate_cuts_long_text_and_says_how_much() {
        assert_eq!(truncate("abcdef", 4), "abcd\n…[2 more characters cut]");
    }
}
