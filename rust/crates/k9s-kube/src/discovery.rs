//! Cache disque de la discovery (ADR-014), pour ne pas refaire 1 à 3 s de requêtes à chaque
//! démarrage. k9s utilise le cache de client-go (`~/.kube/cache/discovery/<hôte>`, 5 min) ; k9s-rs
//! garde son propre format JSON à côté : `<KUBECACHEDIR ou ~/.kube/cache>/k9s-rs/discovery/<hôte>/`.
//!
//! Le format est un seul fichier : la liste des groupes (core compris) et les ressources de chaque
//! group/version. Une discovery avec des groupes en échec n'est pas écrite.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use k8s_openapi::apimachinery::pkg::apis::meta::v1::{
    APIGroup, APIGroupList, APIResourceList, GroupVersionForDiscovery,
};
use serde::{Deserialize, Serialize};

use crate::Error;

/// Durée de vie du cache (`cacheExpiry` de k9s).
pub const DISCOVERY_TTL: Duration = Duration::from_secs(5 * 60);

const FORMAT_VERSION: u32 = 1;
const FILE_NAME: &str = "servergroups-and-resources.json";

/// Une horloge murale injectable (l'âge du fichier survit au processus).
pub type WallClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// Résultat d'une discovery : groupes dans l'ordre du serveur, ressources par group/version.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Discovered {
    /// Les groupes, le core (`""`, version `v1`) en premier.
    pub groups: Vec<APIGroup>,
    /// Les ressources par group/version (`v1`, `apps/v1`…).
    pub resources: BTreeMap<String, APIResourceList>,
    /// Les group/versions en échec et leur erreur (non mis en cache).
    #[serde(default)]
    pub failed: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CacheFile {
    version: u32,
    fetched_at: u64,
    discovered: Discovered,
}

impl Discovered {
    /// `ServerPreferredResources` : une ressource par (groupe, nom), dans la version préférée du
    /// groupe si elle l'y trouve, sinon la première version qui l'a. Sous-ressources exclues.
    /// L'ordre suit le serveur (Go part d'une map, son ordre interne est aléatoire).
    #[must_use]
    pub fn preferred_resources(&self) -> Vec<APIResourceList> {
        let mut chosen: BTreeMap<(String, String), String> = BTreeMap::new();
        let mut lists: Vec<(String, APIResourceList)> = Vec::new();
        for g in &self.groups {
            let preferred = g
                .preferred_version
                .as_ref()
                .map(|p| p.version.as_str())
                .unwrap_or_default();
            for v in &g.versions {
                let Some(list) = self.resources.get(&v.group_version) else {
                    continue;
                };
                lists.push((
                    v.group_version.clone(),
                    APIResourceList {
                        group_version: v.group_version.clone(),
                        resources: Vec::new(),
                    },
                ));
                for r in list.resources.iter().filter(|r| !r.name.contains('/')) {
                    let key = (g.name.clone(), r.name.clone());
                    if chosen.contains_key(&key) && v.version != preferred {
                        continue;
                    }
                    chosen.insert(key, v.group_version.clone());
                }
            }
        }
        for (gv, out) in &mut lists {
            let Some(list) = self.resources.get(gv.as_str()) else {
                continue;
            };
            let group = gv.rsplit_once('/').map_or("", |(g, _)| g);
            out.resources = list
                .resources
                .iter()
                .filter(|r| chosen.get(&(group.to_owned(), r.name.clone())) == Some(gv))
                .cloned()
                .collect();
        }
        lists.into_iter().map(|(_, l)| l).collect()
    }
}

/// Le cache disque de discovery d'un API server.
pub struct DiscoveryCache {
    dir: PathBuf,
    ttl: Duration,
    now: WallClock,
    invalidated: AtomicBool,
}

impl DiscoveryCache {
    /// Le cache pour l'hôte `host` sous `base` (le dossier de cache kube).
    #[must_use]
    pub fn new(base: &Path, host: &str, now: WallClock) -> Self {
        Self {
            dir: base
                .join("k9s-rs")
                .join("discovery")
                .join(to_host_dir(host)),
            ttl: DISCOVERY_TTL,
            now,
            invalidated: AtomicBool::new(false),
        }
    }

    /// Le dossier du cache.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `Invalidate` : la prochaine lecture ignore le disque et le réécrit.
    pub fn invalidate(&self) {
        self.invalidated.store(true, Ordering::SeqCst);
    }

    fn now_secs(&self) -> u64 {
        (self.now)()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    fn read_fresh(&self) -> Option<Discovered> {
        let text = fs::read_to_string(self.dir.join(FILE_NAME)).ok()?;
        let file: CacheFile = serde_json::from_str(&text).ok()?;
        let age = self.now_secs().checked_sub(file.fetched_at)?;
        (file.version == FORMAT_VERSION && age < self.ttl.as_secs()).then_some(file.discovered)
    }

    fn write(&self, d: &Discovered) -> Result<(), Error> {
        fs::create_dir_all(&self.dir)
            .map_err(|e| Error::Io(format!("{}: {e}", self.dir.display())))?;
        let file = CacheFile {
            version: FORMAT_VERSION,
            fetched_at: self.now_secs(),
            discovered: d.clone(),
        };
        let text = serde_json::to_string(&file).map_err(|e| Error::Io(e.to_string()))?;
        let tmp = self.dir.join(format!("{FILE_NAME}.tmp"));
        fs::write(&tmp, text).map_err(|e| Error::Io(format!("{}: {e}", tmp.display())))?;
        fs::rename(&tmp, self.dir.join(FILE_NAME)).map_err(|e| Error::Io(e.to_string()))
    }

    /// Les groupes et ressources du serveur, depuis le disque s'il a moins de 5 min, sinon depuis
    /// l'API server (puis écrits sur disque si aucun groupe n'a échoué).
    ///
    /// # Errors
    /// Liste des groupes impossible à obtenir.
    pub async fn server_groups_and_resources(
        &self,
        client: &kube::Client,
    ) -> Result<Discovered, Error> {
        if !self.invalidated.load(Ordering::SeqCst)
            && let Some(d) = self.read_fresh()
        {
            return Ok(d);
        }
        let d = fetch(client).await?;
        if d.failed.is_empty() {
            if let Err(e) = self.write(&d) {
                tracing::warn!(error = %e, "discovery cache write failed");
            }
            self.invalidated.store(false, Ordering::SeqCst);
        }
        Ok(d)
    }
}

fn ignorable(e: &kube::Error) -> bool {
    matches!(e, kube::Error::Api(s) if s.code == 404 || s.code == 403)
}

/// `ServerGroups` puis les ressources de chaque group/version, en parallèle.
async fn fetch(client: &kube::Client) -> Result<Discovered, Error> {
    let mut groups = Vec::new();
    match client.list_core_api_versions().await {
        Ok(core) => {
            let versions: Vec<GroupVersionForDiscovery> = core
                .versions
                .iter()
                .map(|v| GroupVersionForDiscovery {
                    group_version: v.clone(),
                    version: v.clone(),
                })
                .collect();
            groups.push(APIGroup {
                name: String::new(),
                preferred_version: versions.first().cloned(),
                versions,
                server_address_by_client_cidrs: None,
            });
        }
        Err(e) if ignorable(&e) => {}
        Err(e) => return Err(Error::Kube(e)),
    }
    match client.list_api_groups().await {
        Ok(APIGroupList { groups: gg }) => groups.extend(gg),
        Err(e) if ignorable(&e) => {}
        Err(e) => return Err(Error::Kube(e)),
    }

    let mut set = tokio::task::JoinSet::new();
    let mut seen = HashSet::new();
    for g in &groups {
        for v in &g.versions {
            if !seen.insert(v.group_version.clone()) {
                continue;
            }
            let (client, gv, core) = (client.clone(), v.group_version.clone(), g.name.is_empty());
            set.spawn(async move {
                let res = if core {
                    client.list_core_api_resources(&gv).await
                } else {
                    client.list_api_group_resources(&gv).await
                };
                (gv, res)
            });
        }
    }
    let mut d = Discovered {
        groups,
        ..Discovered::default()
    };
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((gv, Ok(list))) => {
                d.resources.insert(gv, list);
            }
            Ok((gv, Err(e))) => {
                d.failed.insert(gv, e.to_string());
            }
            Err(e) => {
                d.failed.insert(String::new(), e.to_string());
            }
        }
    }
    Ok(d)
}

/// `toHostDir` : retire `https://` ou `http://`, puis remplace chaque caractère hors
/// `[\w/.()]` par `_` (regex Go `[^(\w/.)]`).
#[must_use]
pub fn to_host_dir(host: &str) -> String {
    let h = host.replacen("https://", "", 1).replacen("http://", "", 1);
    h.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '/' | '.' | '(' | ')') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::APIResource;

    use super::*;

    #[test]
    fn host_dir_like_go() {
        assert_eq!(to_host_dir("https://1.2.3.4:6443"), "1.2.3.4_6443");
        assert_eq!(
            to_host_dir("http://localhost:8080/x?y"),
            "localhost_8080/x_y"
        );
        assert_eq!(to_host_dir("https://h/(a)é"), "h/(a)_");
    }

    fn res(name: &str) -> APIResource {
        APIResource {
            name: name.to_owned(),
            kind: name.to_owned(),
            ..APIResource::default()
        }
    }

    #[test]
    fn preferred_resources_like_go() {
        let gv = |gv: &str, v: &str| GroupVersionForDiscovery {
            group_version: gv.to_owned(),
            version: v.to_owned(),
        };
        let d = Discovered {
            groups: vec![APIGroup {
                name: "g".to_owned(),
                versions: vec![gv("g/v1", "v1"), gv("g/v2", "v2")],
                preferred_version: Some(gv("g/v2", "v2")),
                server_address_by_client_cidrs: None,
            }],
            resources: BTreeMap::from([
                (
                    "g/v1".to_owned(),
                    APIResourceList {
                        group_version: "g/v1".to_owned(),
                        resources: vec![res("a"), res("b"), res("a/status")],
                    },
                ),
                (
                    "g/v2".to_owned(),
                    APIResourceList {
                        group_version: "g/v2".to_owned(),
                        resources: vec![res("a")],
                    },
                ),
            ]),
            failed: BTreeMap::new(),
        };
        let pr = d.preferred_resources();
        let names: Vec<(String, Vec<String>)> = pr
            .iter()
            .map(|l| {
                (
                    l.group_version.clone(),
                    l.resources.iter().map(|r| r.name.clone()).collect(),
                )
            })
            .collect();
        assert_eq!(
            names,
            vec![
                ("g/v1".to_owned(), vec!["b".to_owned()]),
                ("g/v2".to_owned(), vec!["a".to_owned()])
            ]
        );
    }
}
