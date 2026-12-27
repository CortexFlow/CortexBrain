use anyhow::Error;
use k8s_openapi::api::core::v1::Pod;
use kube::api::ObjectList;
use kube::{Api, Client};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use tracing::debug;

/// Maximum number of `(tgid, cgroup)` entries kept by [`RequestsCache`].
const REQUESTS_CACHE_SIZE: usize = 500;

#[derive(Clone, Debug)]
struct RequestsCacheEntry {
    cgroup: String,
    frequency: u64,
    last_used: u64,
}

/// LFU cache mapping a process `tgid` to the cgroup path read from procfs.
///
/// The cache is filled lazily by the request flow: callers check it before
/// reading `/proc/<tgid>/cgroup` and insert the path on a miss.
///
/// NOTE: currently it is populated and consulted only by
/// [`crate::metadata::Metadata::try_resolve_docker`]. The cgroup_id/Kubernetes
/// path (`try_resolve_from_cgroup_id`) does not use it yet and should be
/// extended to do so.
#[derive(Clone, Debug)]
pub struct RequestsCache {
    entries: HashMap<u32, RequestsCacheEntry>,
    clock: u64,
}

impl Default for RequestsCache {
    fn default() -> Self {
        Self::new()
    }
}

impl RequestsCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
        }
    }

    /// Return the cached cgroup for `tgid`, updating its LFU metadata.
    pub fn get(&mut self, tgid: u32) -> Option<&str> {
        self.clock = self.clock.saturating_add(1);
        let clock = self.clock;
        let entry = self.entries.get_mut(&tgid)?;
        entry.frequency = entry.frequency.saturating_add(1);
        entry.last_used = clock;
        Some(entry.cgroup.as_str())
    }

    /// Insert or update the cgroup associated with `tgid`.
    pub fn insert(&mut self, tgid: u32, cgroup: String) {
        self.clock = self.clock.saturating_add(1);
        let clock = self.clock;

        if let Some(entry) = self.entries.get_mut(&tgid) {
            entry.cgroup = cgroup;
            entry.last_used = clock;
            return;
        }

        if self.entries.len() >= REQUESTS_CACHE_SIZE
            && let Some(key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| (entry.frequency, entry.last_used))
                .map(|(tgid, _)| *tgid)
        {
            self.entries.remove(&key);
        }

        self.entries.insert(
            tgid,
            RequestsCacheEntry {
                cgroup,
                frequency: 1,
                last_used: clock,
            },
        );
    }

    /// Number of entries currently stored.
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

static REQUESTS_CACHE: LazyLock<Mutex<RequestsCache>> =
    LazyLock::new(|| Mutex::new(RequestsCache::new()));

/// Lock the process-wide request cache, recovering from a poisoned mutex.
pub(crate) fn lock_requests_cache() -> MutexGuard<'static, RequestsCache> {
    REQUESTS_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Clone, Debug, Default)]
pub struct ServiceCache {
    // service_map should maitain the Option Type. Since Option type can be also None
    // it's used to deal all the cases
    pub service_map: Option<HashMap<String, Vec<String>>>,
}
impl ServiceCache {
    pub fn init(&mut self) {
        self.service_map = Some(HashMap::<String, Vec<String>>::new());
    }

    /// Helper function to query all pods form the Kubernetes API
    pub async fn query_all_pods_from_kubeapi(&mut self) -> Result<ObjectList<Pod>, Error> {
        debug!("Connecting to kubernetes client");
        let client = Client::try_default().await?;
        debug!("Querying all the pods");
        let pods: Api<Pod> = Api::all(client);
        let lp = kube::api::ListParams::default(); // default list params
        let pod_list = pods.list(&lp).await?;

        Ok(pod_list)
    }

    /// Helper function to populate and mantain a cache service map
    pub async fn populate_map_with_pod_info(&mut self) -> Result<(), Error> {
        if Client::try_default().await.is_ok() {
            let all_pods = self.query_all_pods_from_kubeapi().await?;

            debug!("Querying and updating all the pods");
            if let Some(map) = self.service_map.as_mut() {
                map.clear();
            }
            for pod in all_pods {
                let (Some(name), Some(uid), Some(namespace)) = (
                    pod.metadata.name.clone(),
                    pod.metadata.uid.clone(),
                    pod.metadata.namespace.clone(),
                ) else {
                    continue;
                };
                let annotations = pod.metadata.annotations.clone().unwrap_or_default();

                // docs from kubernetes
                // Annotations is an unstructured key value map stored with a resource that
                // may be set by external tools to store and retrieve arbitrary metadata.
                // They are not queryable and should be preserved when modifying objects.
                //More info: https://kubernetes.io/docs/concepts/overview/working-with-objects/annotations

                if let Some(map) = self.service_map.as_mut() {
                    // static pods are managed by the kubelet itself instead all the other pods
                    // are managed by controllers without the need of the API server
                    // the kubelet mirrors the static pods but the UID does not match the real signature of the pod (verified)
                    // so the algorithm check if the pod is static by checking if the annotations contains the word 'file' or 'http'
                    // reference for the labels: https://kubernetes.io/docs/reference/labels-annotations-taints/
                    // and copies the config.hash (aka the signature of the static pod) into the service cache instead of the UID

                    // more about static pods: https://medium.com/@iamsteffinissac/mastering-static-pods-in-kubernetes-bootstrapping-troubleshooting-mirror-pods-advanced-update-a35a5f95e329

                    let is_static_pod = annotations
                        .get("kubernetes.io/config.source")
                        .is_some_and(|a| a == "file" || a == "http");

                    let key = if is_static_pod {
                        annotations
                            .get("kubernetes.io/config.hash")
                            .cloned()
                            .unwrap_or(uid)
                    } else {
                        uid
                    };
                    map.insert(key, vec![name, namespace]);
                }
            } // insert the pod name and uid from the KubeAPI
        } else {
            debug!("Kubernetes environment not available");
        }

        Ok(())
    }

    pub async fn get_from_cache(&self, container_id: &str) -> Option<&Vec<String>> {
        // pass a container_id and returns the object meta infos:
        /* pub struct ObjectMeta {
            pub annotations: Option<BTreeMap<String, String>>,
            pub creation_timestamp: Option<Time>,
            pub deletion_grace_period_seconds: Option<i64>,
            pub deletion_timestamp: Option<Time>,
            pub finalizers: Option<Vec<String>>,
            pub generate_name: Option<String>,
            pub generation: Option<i64>,
            pub labels: Option<BTreeMap<String, String>>,
            pub managed_fields: Option<Vec<ManagedFieldsEntry>>,
            pub name: Option<String>,
            pub namespace: Option<String>,
            pub owner_references: Option<Vec<OwnerReference>>,
            pub resource_version: Option<String>,
            pub self_link: Option<String>,
            pub uid: Option<String>,
        } */

        if let Some(map) = self.service_map.as_ref() {
            // cache hit that contains ["name","namespace"] or None
            if let Some(cached_metadata) = map.get(container_id) {
                Some(cached_metadata)
            } else {
                None
            }
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_cache_lifecycle() {
        let mut cache = RequestsCache::new();

        assert_eq!(cache.len(), 0);
        assert_eq!(cache.get(42), None);

        cache.insert(42, "/docker/first".to_string());
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(42), Some("/docker/first"));

        cache.insert(42, "/docker/second".to_string());
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(42), Some("/docker/second"));
    }

    #[test]
    fn requests_cache_evicts_least_frequently_used_entry() {
        let mut cache = RequestsCache::new();
        for tgid in 1..=REQUESTS_CACHE_SIZE as u32 {
            cache.insert(tgid, format!("/cgroup/{tgid}"));
        }

        // Give every entry a distinct frequency: tgid 1 -> 2, ..., N -> N+1.
        for tgid in 1..=REQUESTS_CACHE_SIZE as u32 {
            for _ in 0..tgid {
                assert!(cache.get(tgid).is_some());
            }
        }

        let newest = REQUESTS_CACHE_SIZE as u32 + 1;
        let newest_cgroup = format!("/cgroup/{newest}");
        cache.insert(newest, newest_cgroup.clone());

        assert_eq!(cache.len(), REQUESTS_CACHE_SIZE);
        assert_eq!(
            cache.get(1),
            None,
            "least frequently used entry must be evicted"
        );
        assert_eq!(cache.get(2), Some("/cgroup/2"));
        assert_eq!(cache.get(newest), Some(newest_cgroup.as_str()));
    }

    #[test]
    fn lock_requests_cache_recovers_from_poison() {
        let _ = std::thread::spawn(|| {
            let _guard = REQUESTS_CACHE.lock().unwrap();
            panic!("poison the request cache mutex");
        })
        .join();

        let guard = lock_requests_cache();
        assert_eq!(guard.len(), 0);
    }
}
