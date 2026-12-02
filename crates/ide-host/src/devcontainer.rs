//! Dev containers as the backend sees them: the Dev Containers CLI, and which containers a
//! window is open in.

use crate::Host;
use ide_command::command;
use ide_core::{IdeError, IdeResult};
use ide_docker::{DockerEndpoint, DockerInfo};
use ide_remote::devcontainer::Target;
use ide_workspace::devcontainer::HostRequirements;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use specta::Type;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The Dev Containers CLI: the IDE-managed copy (Settings › Languages & Frameworks › Language Servers) or one on `PATH`.
pub fn cli(data_dir: &Path) -> IdeResult<PathBuf> {
    ide_tools::Tools::new(data_dir)
        .info("devcontainer", &[])
        .ok()
        .and_then(|t| t.path)
        .map(ide_core::IpcPath::into_path_buf)
        .ok_or_else(|| {
            IdeError::unavailable(
                "The Dev Containers CLI is not installed. Install it in Settings › Languages & Frameworks › Language Servers.",
            )
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ShortfallResource {
    Cpus,
    Memory,
}

/// A `hostRequirements` entry Docker's CPUs or memory fall short of (memory in bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Shortfall {
    pub resource: ShortfallResource,
    pub required: u64,
    pub available: u64,
}

/// Where `info` falls short of `req`. Storage is not compared: Docker does not report the free
/// space of its disk. The daemon's `MemTotal` is always a little under the nominal size of the
/// RAM, so 90% of the memory asked for is enough.
pub fn shortfalls(req: &HostRequirements, info: &DockerInfo) -> Vec<Shortfall> {
    let mut out = Vec::new();
    if let Some(cpus) = req.cpus.filter(|c| *c > info.cpus) {
        out.push(Shortfall { resource: ShortfallResource::Cpus, required: cpus.into(), available: info.cpus.into() });
    }
    if let Some(memory) = req.memory.filter(|m| u128::from(info.memory) * 10 < u128::from(*m) * 9) {
        out.push(Shortfall { resource: ShortfallResource::Memory, required: memory, available: info.memory });
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RequirementsCheck {
    pub shortfalls: Vec<Shortfall>,
}

/// Whether Docker has what the project's `hostRequirements` ask for, before a dev container is
/// built. Nothing is reported when there is nothing to build (the project's container already
/// runs) and when Docker or the configuration can't be read: the open flow reports those itself.
#[command(trust = trusted)]
pub async fn devcontainer_requirements(host: &Host, root: String, config: String) -> IdeResult<RequirementsCheck> {
    let root = PathBuf::from(root);
    let config = Target::relative(&root, &config).config().map(Path::to_owned);
    let Some(path) = config.clone().or_else(|| ide_workspace::devcontainer::find(&root)) else {
        return Ok(RequirementsCheck::default());
    };
    let req = ide_workspace::devcontainer::load_file(&path).map(|c| c.host_requirements).unwrap_or_default();
    if req == HostRequirements::default() {
        return Ok(RequirementsCheck::default());
    }
    let target = Target::new(&root, Some(path));
    if crate::mcp::devcontainer::project_running(host, &target).await.unwrap_or(false) {
        return Ok(RequirementsCheck::default());
    }
    let info = host.blocking(|| ide_docker::info(&DockerEndpoint::Default)).await;
    Ok(match info {
        Ok(info) => RequirementsCheck { shortfalls: shortfalls(&req, &info) },
        Err(_) => RequirementsCheck::default(),
    })
}

ide_command::domain!(devcontainer: devcontainer_requirements);

/// The containers a window is attached to (Reopen in Container), by id. A container may be held
/// by more than one window.
#[derive(Default)]
pub struct AttachedContainers(Mutex<Vec<String>>);

impl AttachedContainers {
    /// Marks `id` attached until the returned guard is dropped.
    pub fn hold(self: &Arc<Self>, id: &str) -> AttachedContainer {
        self.0.lock().push(id.to_owned());
        AttachedContainer { set: self.clone(), id: id.to_owned() }
    }

    /// Whether a window is attached to the container `id` (a full id or a prefix of one).
    pub fn contains(&self, id: &str) -> bool {
        !id.is_empty() && self.0.lock().iter().any(|held| held.starts_with(id) || id.starts_with(held.as_str()))
    }
}

/// A window's attachment to a container, released on drop.
pub struct AttachedContainer {
    set: Arc<AttachedContainers>,
    id: String,
}

impl Drop for AttachedContainer {
    fn drop(&mut self) {
        let mut held = self.set.0.lock();
        if let Some(at) = held.iter().position(|id| *id == self.id) {
            held.remove(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn docker(cpus: u32, memory: u64) -> DockerInfo {
        DockerInfo { cpus, memory }
    }

    #[test]
    fn requirements_are_met_or_fall_short() {
        let req = HostRequirements { cpus: Some(4), memory: Some(8 * GIB), storage: Some(64 * GIB) };
        assert!(shortfalls(&req, &docker(4, 8 * GIB)).is_empty());
        assert!(shortfalls(&HostRequirements::default(), &docker(1, 1)).is_empty());
        assert_eq!(
            shortfalls(&req, &docker(2, 16 * GIB)),
            [Shortfall { resource: ShortfallResource::Cpus, required: 4, available: 2 }]
        );
        assert_eq!(
            shortfalls(&req, &docker(8, 4 * GIB)),
            [Shortfall { resource: ShortfallResource::Memory, required: 8 * GIB, available: 4 * GIB }]
        );
        assert_eq!(shortfalls(&req, &docker(1, GIB)).len(), 2);
    }

    #[test]
    fn memory_is_enough_from_ninety_percent() {
        let req = HostRequirements { memory: Some(8 * GIB), ..Default::default() };
        let gib = |g: f64| (g * GIB as f64) as u64;
        assert!(shortfalls(&req, &docker(1, gib(7.65))).is_empty());
        assert!(shortfalls(&req, &docker(1, gib(7.25))).is_empty());
        assert_eq!(shortfalls(&req, &docker(1, gib(7.1))).len(), 1);
        assert_eq!(shortfalls(&req, &docker(1, 4 * GIB)).len(), 1);
    }

    #[test]
    fn a_container_stays_attached_until_every_window_released_it() {
        let set = Arc::new(AttachedContainers::default());
        let id = "3f1c2b9a7d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8";
        let (first, second) = (set.hold(id), set.hold(id));
        assert!(set.contains(id) && set.contains(&id[..12]));
        assert!(!set.contains("ffffffffffff") && !set.contains(""));
        drop(first);
        assert!(set.contains(id));
        drop(second);
        assert!(!set.contains(id));
    }
}
