use anyhow::Error;
use kube::Client;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{debug, info};

use crate::service_cache::{ServiceCache, lock_requests_cache};

/// Detected container runtime.
#[derive(Debug, Clone, PartialEq)]
pub enum ContainerRuntime {
    Docker,
    Kubernetes,
    Unknown,
}

/// Result of a [`RequestsCache`] lookup performed during metadata enrichment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestCacheOutcome {
    Hit,  // The tgid was present in the request cache.
    Miss, // The tgid was not present in the request cache.
}

/// Process / container metadata enriched by service discovery.
/// Built from raw eBPF data and enriched with a cgroup -> Docker -> K8s lookup.
#[derive(Debug, Clone)]
pub struct Metadata {
    pub tgid: Option<u32>,
    pub cgroup_id: Option<u64>,
    pub command: String,
    pub runtime: ContainerRuntime,
    pub container_name: Option<String>,
    pub container_id: Option<String>,
    pub pod_name: Option<String>,
    pub namespace: Option<String>,
    pub host_os: Option<String>, //Marker for events that are not associated with a container.
    pub request_cache_outcome: Option<RequestCacheOutcome>, // outcome from the request cache. can ebe Hit or Miss
}

impl Metadata {
    /// Build base metadata from eBPF data.
    pub fn from_ebpf(tgid: Option<u32>, cgroup_id: Option<u64>, command: &[u8]) -> Self {
        let command = String::from_utf8_lossy(command)
            .trim_end_matches('\0')
            .to_string();
        Self {
            tgid,
            cgroup_id,
            command,
            runtime: ContainerRuntime::Unknown,
            container_name: None,
            container_id: None,
            pod_name: None,
            namespace: None,
            host_os: None,
            request_cache_outcome: None,
        }
    }

    /// Lookup rules: prefer cgroup_id (v2), fall back to /proc/<tgid>/cgroup (v1).
    ///
    /// 1. If cgroup_id is set and non-zero, resolve it via /sys/fs/cgroup (cgroup v2).
    /// 2. Otherwise (cgroup v1, or eBPF didn't provide cgroup_id), fall back to reading
    ///    /host/proc/<tgid>/cgroup.
    ///
    /// NOTE: [`RequestsCache`] is currently consulted only by
    /// [`Self::try_resolve_docker`]. The cgroup_id/Kubernetes path does not use it
    /// yet and should be extended to do so.
    pub async fn enrich(&mut self, cache: &Arc<RwLock<ServiceCache>>) {
        self.request_cache_outcome = None;
        if let Some(cgid) = self.cgroup_id
            && cgid != 0
            && self.try_resolve_from_cgroup_id(cgid, cache).await
        {
            self.host_os = None;
            return;
        } else {
            debug!("An error occured during cgroup_id resolution.Trying with docker and tgid");
        }
        if let Some(tgid) = self.tgid
            && self.try_resolve_docker(tgid, cache).await
        {
            self.host_os = None;
            return;
        } else {
            debug!("Cannot resolve tgid with Docker");
        }
        self.mark_host_os_if_no_container();
    }

    /// Tag events that were not resolved to a container with the fixed marker
    /// value `host_os`.
    fn mark_host_os_if_no_container(&mut self) {
        if self.container_id.is_some() || self.container_name.is_some() {
            self.host_os = None;
        } else {
            self.host_os = Some("host_os".to_string());
        }
    }

    /// Resolve pod/container from a kernel cgroup_id by walking /sys/fs/cgroup (v2).
    /// Returns true if resolution succeeded (pod_uid extracted), false to allow caller fallback.
    ///
    /// only for k8s
    ///
    /// TODO(request-cache): consult [`RequestsCache`] by tgid also in this path.
    /// Currently the cache is only used by [`Self::try_resolve_docker`]; extending
    /// it here would avoid walking /sys/fs/cgroup for repeated tgid values.
    async fn try_resolve_from_cgroup_id(
        &mut self,
        cgroup_id: u64,
        cache: &Arc<RwLock<ServiceCache>>,
    ) -> bool {
        let Some(cgroup_path) = find_cgroup_path_by_id(cgroup_id) else {
            debug!(
                "cgroup_id {} not found under {}",
                cgroup_id, "/host/sys/fs/cgroup"
            );
            return false;
        };

        if let Some(id) = extract_pod_uid(cgroup_path.to_string_lossy().to_string())
            && Client::try_default().await.is_ok()
        {
            self.container_id = Some(id.clone());
            debug!(
                "Resolving container id {:?} using the pod UID",
                self.container_id
            );
            self.runtime = ContainerRuntime::Kubernetes;

            // get pod from cache
            // acquire cache lock
            let cache_lock = cache.read().await;
            match cache_lock.get_from_cache(&id).await {
                Some(cached_data) => {
                    self.pod_name = Some(cached_data[0].clone());
                    self.namespace = Some(cached_data[1].clone());
                    return true;
                }
                None => {
                    return false;
                }
            }
        }
        false
    }

    /// Docker resolution via local filesystem.
    /// This part is triggered when the container is already detected
    // TODO: this is working for Linux, can anyone check if this works on macOs systems ?
    pub async fn try_resolve_docker(
        &mut self,
        tgid: u32,
        cache: &Arc<RwLock<ServiceCache>>,
    ) -> bool {
        // Step 1: resolve the cgroup path. The request cache is filled by the
        // event flow itself, so repeated events from the same tgid avoid procfs.
        //
        // NOTE: at the moment this is the only RequestsCache lookup site. The
        // cgroup_id/Kubernetes path does not use the cache yet.
        let cached_cgroup = {
            let mut requests_cache = lock_requests_cache();
            requests_cache.get(tgid).map(str::to_owned)
        };
        self.request_cache_outcome = Some(if cached_cgroup.is_some() {
            RequestCacheOutcome::Hit
        } else {
            RequestCacheOutcome::Miss
        });

        let cgroup_path = match cached_cgroup {
            Some(cgroup_path) => cgroup_path,
            None => {
                let Some(cgroup_info) = get_cgroup_info(tgid) else {
                    return false;
                };

                // Extract the actual path from the cgroup file (format: hierarchy:id:path)
                let cgroup_path = cgroup_info
                    .lines()
                    .filter_map(|line| line.split(':').nth(2))
                    .next()
                    .unwrap_or("")
                    .to_string();

                if cgroup_path.is_empty() {
                    info!("cgroup_path is empty");
                    return false;
                }

                let mut requests_cache = lock_requests_cache();
                requests_cache.insert(tgid, cgroup_path.clone());
                cgroup_path
            }
        };

        // Step 2: extract container ID from the path
        if let Some(id) = extract_container_id_from_path(&cgroup_path) {
            self.container_id = Some(id.clone());
            debug!(
                "Resolving container id {:?} using the docker fs",
                self.container_id
            );
            self.runtime = ContainerRuntime::Docker;

            let cache_lock = cache.read().await;
            match cache_lock.get_from_cache(&id).await {
                Some(cached_data) => {
                    self.container_name = Some(cached_data[0].clone());
                    self.namespace = Some(cached_data[1].clone());
                }
                None => match resolve_docker_name(&id) {
                    Some(name) => {
                        self.container_name = Some(name);
                        self.namespace = None;
                        return true;
                    }
                    None => return false,
                },
            }
        }
        false
    }
}

/// Helpers

/// Helper function to extract the container ID from a cgroup path, supporting multiple prefixes.
/// Supports Docker, Containerd, CRI-O, Docker cgroup V1.
/// Used in try_resolve_docker function
fn extract_container_id_from_path(cgroup_path: &str) -> Option<String> {
    let parts: Vec<&str> = cgroup_path.split('/').collect();

    for part in &parts {
        // Docker with systemd (docker-<id>.scope)
        if let Some(id) = part.strip_prefix("docker-") {
            return Some(id.strip_suffix(".scope").unwrap_or(id).to_string());
        }
        // containerd (cri-containerd-<id>.scope)
        if let Some(id) = part.strip_prefix("cri-containerd-") {
            return Some(id.strip_suffix(".scope").unwrap_or(id).to_string());
        }
        // CRI-O (crio-<id>.scope)
        if let Some(id) = part.strip_prefix("crio-") {
            return Some(id.strip_suffix(".scope").unwrap_or(id).to_string());
        }
        // Docker cgroup v1 plain (/docker/<id>)
        if *part == "docker" {
            if let Some(next) =
                parts.get(parts.iter().position(|p| *p == "docker").unwrap_or(0) + 1)
            {
                return Some(next.to_string());
            }
        }
    }

    None
}

/// Resolve a Docker container name by reading config.v2.json.
fn resolve_docker_name(container_id: &str) -> Option<String> {
    // TODO: Does this work on macOs?
    let path = format!("/var/lib/docker/containers/{}/config.v2.json", container_id);
    let json_str = fs::read_to_string(&path).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&json_str).ok()?;
    let image_name = parsed
        .get("Config")?
        .get("Image")?
        .as_str()?
        .trim_start_matches('/');
    if image_name.is_empty() {
        return None; // if images is empty returns None
    }

    Some(image_name.to_string())
}

/// Helper function to extract the pod name, called 'target' from a vector of splits ['','','']
fn extract_target_from_splits(splits: Vec<&str>, target: &str) -> Result<usize, Error> {
    for (index, split) in splits.iter().enumerate() {
        // find the split that contains the word 'pod'
        if split.contains(target) {
            debug!("Target index; {}", index);
            return Ok(index);
        }
    }
    Err(Error::msg("'-pod' word not found in split"))
}

fn extract_pod_uid(cgroup_path: String) -> Option<String> {
    // example of cgroup path:
    // /sys/fs/cgroup/kubelet.slice/kubelet-kubepods.slice/kubelet-kubepods-besteffort.slice/kubelet-kubepods-besteffort-pod93580201_87d5_44e6_9779_f6153ca17637.slice
    // or
    // /sys/fs/cgroup/kubelet.slice/kubelet-kubepods.slice/kubelet-kubepods-burstable.slice/kubelet-kubepods-burstable-poddd3a1c6b_af40_41b1_8e1c_9e31fe8d96cb.slice

    // split the path by "/"
    let splits: Vec<&str> = cgroup_path.split("/").collect();
    debug!("Debugging splits: {:?}", &splits);

    let index = extract_target_from_splits(splits.clone(), "-pod").ok();

    match index {
        Some(idx) => {
            let pod_split = splits[idx]
                .trim_start_matches("kubelet-kubepods-besteffort-")
                .trim_start_matches("kubelet-kubepods-burstable-")
                .trim_start_matches("kubepods-besteffort-")
                .trim_start_matches("kubepods-burstable-");

            let uid_ = pod_split
                .trim_start_matches("pod")
                .trim_end_matches(".slice"); //return uids with underscore (_) [ex.dd3a1c6b_af40_41b1_8e1c_9e31fe8d96cb]

            let uid = Some(uid_.replace("_", "-"));
            uid
        }
        None => {
            debug!("Index returned a value of None");
            None
        }
    }
}

/// Scans /sys/fs/cgroup recursively and return the path of the directory that
/// matches cgroup_id. This lookup is guaranteed because of the structure of the cgroup v2 in linux
fn find_cgroup_path_by_id(cgroup_id: u64) -> Option<PathBuf> {
    let root = Path::new("/host/sys/fs/cgroup");
    let mut stack = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let meta = match fs::metadata(&dir) {
            Ok(m) => m,
            Err(_) => continue,
        };

        if meta.ino() == cgroup_id {
            return Some(dir);
        }

        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                }
            }
        }
    }

    None
}

fn get_cgroup_info(tgid: u32) -> Option<String> {
    let cgroup_info = match fs::read_to_string(format!("/proc/{}/cgroup", tgid)) {
        Ok(s) => return Some(s),
        Err(e) => {
            debug!("Cannot read /proc/{}/cgroup: {}", tgid, e);
            return None;
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_container_id_docker_systemd() {
        let path = "/sys/fs/cgroup/system.slice/docker-13abd64c0ba349975a762476c9703b642d18077eabeb3aa1d941132048afc861.scope";
        assert_eq!(
            extract_container_id_from_path(path),
            Some("13abd64c0ba349975a762476c9703b642d18077eabeb3aa1d941132048afc861".to_string())
        );
    }

    #[test]
    fn test_extract_container_id_containerd() {
        let path = "/sys/fs/cgroup/kubepods.slice/kubepods-besteffort.slice/kubepods-besteffort-podb8701d38_3791_422d_ad15_890ad1a0844b.slice/cri-containerd-abc123.scope";
        assert_eq!(
            extract_container_id_from_path(path),
            Some("abc123".to_string())
        );
    }

    #[test]
    fn test_extract_container_id_docker_v1() {
        let path = "/docker/13abd64c0ba349975a762476c9703b642d18077eabeb3aa1d941132048afc861";
        assert_eq!(
            extract_container_id_from_path(path),
            Some("13abd64c0ba349975a762476c9703b642d18077eabeb3aa1d941132048afc861".to_string())
        );
    }

    #[test]
    fn test_extract_container_id_not_found() {
        let path = "/sys/fs/cgroup/system.slice/systemd-journald.service";
        assert_eq!(extract_container_id_from_path(path), None);
    }

    #[test]
    fn from_ebpf_leaves_host_os_unset() {
        let metadata = Metadata::from_ebpf(Some(42), Some(123), b"worker\0");
        assert_eq!(metadata.host_os, None);
        assert_eq!(metadata.request_cache_outcome, None);
    }

    #[test]
    fn enrich_marks_events_without_container_as_host() {
        let mut metadata = Metadata::from_ebpf(None, None, b"host-process");
        metadata.mark_host_os_if_no_container();
        assert_eq!(
            metadata.host_os.as_deref(),
            Some("host_os"),
            "host events must carry the fixed host_os marker"
        );
    }

    #[test]
    fn enrich_does_not_mark_events_with_container_as_host() {
        for (container_name, container_id) in [
            (Some("container-a".to_string()), None),
            (None, Some("container-id".to_string())),
        ] {
            let mut metadata = Metadata::from_ebpf(Some(42), Some(123), b"worker\0");
            metadata.container_name = container_name;
            metadata.container_id = container_id;
            metadata.host_os = Some("stale-os".to_string());

            metadata.mark_host_os_if_no_container();

            assert_eq!(
                metadata.host_os, None,
                "container events must not be tagged as host"
            );
        }
    }

    #[test]
    fn resolve_docker_name_test() {
        use std::process::Command;
        // create a docker container from a testing image
        let create_test_container_command = Command::new("/usr/bin/docker")
            .args(["run", "--rm", "-d", "busybox:latest"])
            .output()
            .expect("Cannot create test container");
        let output = create_test_container_command.stdout;
        let container_id = String::from_utf8(output)
            .expect("Cannot extract container id")
            .trim()
            .to_string();
        println!("{}", &container_id);
        let docker_container_name = match resolve_docker_name(&container_id) {
            Some(name) => Some(name),
            None => None,
        };

        assert_eq!(docker_container_name, Some("busybox:latest".to_string()))
    }
    // TODO: missing tests for extract_pod_uid, extract_target_from_splits, try_resolve_docker, try_resolve_k8s, enrich.
}
