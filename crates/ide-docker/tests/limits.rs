//! Resource limits and OOM against a real local daemon. Skips (with the reason printed) without
//! one or without `alpine:latest`; never pulls an image.

use ide_docker::{DockerAvailability, DockerEndpoint};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn docker_output(docker: &Path, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(docker).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The exit code `docker wait` prints; `None` when the container is still running after `limit`.
fn wait_exit(docker: &Path, id: &str, limit: Duration) -> Option<String> {
    let mut child = std::process::Command::new(docker)
        .args(["wait", id])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("cannot run docker wait");
    let deadline = Instant::now() + limit;
    while child.try_wait().expect("docker wait").is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    Some(out.trim().to_owned())
}

/// Removes the test containers (never any other) when dropped, also after a panic.
struct Containers(PathBuf, Vec<String>);

impl Drop for Containers {
    fn drop(&mut self) {
        for name in &self.1 {
            assert!(name.starts_with("oi-dclimits-"));
            let _ = std::process::Command::new(&self.0).args(["rm", "-f", name]).output();
        }
    }
}

#[test]
fn limits_usage_and_out_of_memory_on_a_real_container() {
    let ep = DockerEndpoint::Default;
    let Some(docker) = ide_docker::docker_executable() else {
        eprintln!("skipped: docker is not installed");
        return;
    };
    if !matches!(ide_docker::availability(&ep), DockerAvailability::Ready { .. })
        || !ide_docker::endpoint_is_local(&ep).unwrap_or(false)
    {
        eprintln!("skipped: no local Docker daemon is ready");
        return;
    }
    if docker_output(&docker, &["image", "inspect", "--format", "{{.Id}}", "alpine:latest"]).is_none() {
        eprintln!("skipped: the image alpine:latest is not present locally (it is not pulled here)");
        return;
    }
    let pid = std::process::id();
    let (limited, oom) = (format!("oi-dclimits-{pid}-limited"), format!("oi-dclimits-{pid}-oom"));
    let _remove = Containers(docker.clone(), vec![limited.clone(), oom.clone()]);

    let info = ide_docker::info(&ep).unwrap();
    assert!(info.cpus >= 1 && info.memory > 0, "{info:?}");

    let id = docker_output(
        &docker,
        &["run", "-d", "--name", &limited, "--memory", "64m", "--cpus", "0.5", "alpine:latest", "sleep", "60"],
    )
    .expect("cannot start the limited container");
    let r = ide_docker::container_resources(&ep, &id).unwrap();
    assert_eq!((r.cpus, r.memory, r.running, r.oom_killed), (Some(0.5), Some(64 << 20), true, false));
    let stats = ide_docker::container_stats_many(&ep, std::slice::from_ref(&id)).unwrap();
    assert!(stats[&id].mem_usage.contains("MiB") || stats[&id].mem_usage.contains("KiB"), "{:?}", stats[&id]);

    // PID 1 grows until the kernel kills it at the limit.
    let id = docker_output(
        &docker,
        &["run", "-d", "--name", &oom, "--memory", "16m", "--memory-swap", "16m", "alpine:latest", "tail", "/dev/zero"],
    )
    .expect("cannot start the memory hog");
    assert_eq!(wait_exit(&docker, &id, Duration::from_secs(60)).as_deref(), Some("137"), "the memory hog never exited");
    let r = ide_docker::container_resources(&ep, &id).unwrap();
    eprintln!("OOMKilled on this daemon: {}", r.oom_killed);
    assert_eq!((r.exit_code, r.running, r.memory), (Some(137), false, Some(16 << 20)));
    assert!(r.oom_killed);
}
