//! Spike S1 (jetable) : des reflectors kube-rs dynamiques sur N GVR, comme la factory de k9s
//! (`internal/watch/factory.go`). Lecture seule : list + watch, rien d'autre.
//!
//! Usage : reflector [--max N] [--secs S] [--only plural[,plural...]] [--strip]

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use futures::StreamExt;
use kube::{
    Api, Client,
    api::DynamicObject,
    discovery::{ApiCapabilities, ApiResource, Discovery, Scope, verbs},
    runtime::{WatchStreamExt, reflector, watcher},
};

/// Ressources jamais chargées : le spike ne garde pas de secrets en mémoire.
const SKIP: &[&str] = &["secrets"];

#[derive(Default, Clone)]
struct GvrStat {
    synced_after: Option<Duration>,
    errors: u32,
    last_error: Option<String>,
}

struct Args {
    max: usize,
    secs: u64,
    only: Option<Vec<String>>,
    strip: bool,
}

fn parse_args() -> Result<Args> {
    let mut args = Args { max: 50, secs: 60, only: None, strip: false };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--max" => args.max = it.next().context("--max N")?.parse()?,
            "--secs" => args.secs = it.next().context("--secs S")?.parse()?,
            "--only" => {
                args.only = Some(it.next().context("--only a,b")?.split(',').map(str::to_owned).collect())
            }
            "--strip" => args.strip = true,
            other => anyhow::bail!("argument inconnu : {other}"),
        }
    }
    Ok(args)
}

fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(0)
}

fn gvr_key(ar: &ApiResource) -> String {
    if ar.group.is_empty() {
        format!("{}/{}", ar.version, ar.plural)
    } else {
        format!("{}/{}/{}", ar.group, ar.version, ar.plural)
    }
}

/// Les ressources listables et watchables, dans l'ordre alphabétique des groupes (core d'abord).
fn pick(discovery: &Discovery, args: &Args) -> Vec<(ApiResource, ApiCapabilities)> {
    discovery
        .groups_alphabetical()
        .into_iter()
        .flat_map(|g| g.recommended_resources())
        .filter(|(ar, caps)| {
            caps.supports_operation(verbs::LIST)
                && caps.supports_operation(verbs::WATCH)
                && !SKIP.contains(&ar.plural.as_str())
                && args.only.as_ref().is_none_or(|o| o.iter().any(|p| p == &ar.plural))
        })
        .take(args.max)
        .collect()
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let args = parse_args()?;
    let t0 = Instant::now();
    // Le chemin réseau vers l'API server bloque parfois une grosse réponse sans jamais la finir
    // (vu aussi avec `kubectl --disable-compression`) : gzip et un délai de lecture court, puis
    // le backoff du watcher relance la liste. Le watch est fermé par le serveur toutes les 15 s
    // (`timeout(15)`), sinon un GVR calme dépasse le délai de lecture.
    let mut config = kube::Config::infer().await.context("kubeconfig courant")?;
    config.read_timeout = Some(Duration::from_secs(20));
    let client = Client::try_from(config)?;
    let version = client.apiserver_version().await?;
    let t_client = t0.elapsed();

    let discovery = Discovery::new(client.clone()).run().await?;
    let t_discovery = t0.elapsed();
    let picked = pick(&discovery, &args);
    println!(
        "serveur {} · client {:?} · discovery {:?} · {} GVR retenus",
        version.git_version,
        t_client,
        t_discovery - t_client,
        picked.len()
    );

    let stats: Arc<Mutex<BTreeMap<String, GvrStat>>> = Arc::default();
    let mut stores = Vec::new();
    let start = Instant::now();

    for (ar, caps) in picked {
        let key = gvr_key(&ar);
        let api: Api<DynamicObject> = Api::all_with(client.clone(), &ar);
        let writer = reflector::store::Writer::new(ar.clone());
        let reader = writer.as_reader();
        stores.push((key.clone(), caps.scope.clone(), reader.clone()));
        stats.lock().expect("lock").insert(key.clone(), GvrStat::default());

        // Le flux du watcher, branché sur le store : erreurs comptées, backoff par défaut.
        let stats_w = stats.clone();
        let key_w = key.clone();
        let args_strip = args.strip;
        tokio::spawn(async move {
            let strip = args_strip;
            let stream = watcher(api, watcher::Config::default().any_semantic().timeout(15))
                .default_backoff()
                // --strip : les managedFields pèsent lourd et k9s les masque déjà à l'affichage.
                .modify(move |o: &mut DynamicObject| {
                    if strip {
                        o.metadata.managed_fields = None;
                    }
                })
                .reflect(writer);
            futures::pin_mut!(stream);
            while let Some(ev) = stream.next().await {
                if let Err(e) = ev {
                    let mut s = stats_w.lock().expect("lock");
                    let st = s.entry(key_w.clone()).or_default();
                    st.errors += 1;
                    st.last_error = Some(e.to_string());
                }
            }
        });

        // Le temps de première synchro de ce GVR.
        let stats_r = stats.clone();
        tokio::spawn(async move {
            if reader.wait_until_ready().await.is_ok() {
                stats_r.lock().expect("lock").entry(key).or_default().synced_after = Some(start.elapsed());
            }
        });
    }

    let deadline = start + Duration::from_secs(args.secs);
    let mut peak_rss = 0;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let objects: usize = stores.iter().map(|(_, _, r)| r.len()).sum();
        let s = stats.lock().expect("lock");
        let synced = s.values().filter(|st| st.synced_after.is_some()).count();
        let in_error = s.values().filter(|st| st.errors > 0).count();
        let rss = rss_kib();
        peak_rss = peak_rss.max(rss);
        println!(
            "t={:>3}s · synchro {synced}/{} · en erreur {in_error} · objets {objects} · RSS {} Mio",
            start.elapsed().as_secs(),
            s.len(),
            rss / 1024
        );
    }

    let s = stats.lock().expect("lock");
    println!("\n== résumé ==");
    let mut synced: Vec<_> = s.iter().filter_map(|(k, st)| st.synced_after.map(|d| (d, k))).collect();
    synced.sort();
    if let (Some(first), Some(last)) = (synced.first(), synced.last()) {
        println!("1re synchro : la plus rapide {:?} ({}), la plus lente {:?} ({})", first.0, first.1, last.0, last.1);
    }
    for (key, scope, reader) in &stores {
        let st = &s[key];
        let scope = if matches!(scope, Scope::Namespaced) { "ns" } else { "cluster" };
        let sync = st.synced_after.map_or("jamais".to_owned(), |d| format!("{d:.2?}"));
        let err = st.last_error.as_deref().map(|e| format!(" · {} erreurs, dernière : {e}", st.errors)).unwrap_or_default();
        println!("{key:<60} {scope:<7} {:>6} objets · synchro {sync}{err}", reader.len());
    }
    println!("RSS final {} Mio · pic {} Mio", rss_kib() / 1024, peak_rss / 1024);
    Ok(())
}
