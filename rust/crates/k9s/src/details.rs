//! Les vues YAML et describe côté cluster, et la suppression (`dao.Generic.ToYAML`,
//! `dao.Describe`, `dao.Generic.Delete`, `Pod.killCmd`).
//!
//! Trois coutures pour les tests, qui ne touchent jamais un cluster : [`ClusterOps`] (lecture
//! d'un objet, `CanI`, suppression), [`DescribeRunner`] (le processus `kubectl describe`) et
//! [`Deleter`] (l'exécution d'une [`DeleteRequest`]).
//!
//! Écarts avec le Go :
//! - le YAML vient d'une lecture fraîche sur le serveur (Go lit le cache des informers pour les
//!   ressources connues) : le cache des watchs ôte les `managedFields` (ADR-014) ;
//! - describe lance `kubectl describe` avec les flags de la session (Go appelle la bibliothèque
//!   de kubectl) : il faut `kubectl` dans le `PATH` ; `--as-group` est répété par groupe (Go les
//!   joint par une virgule dans `runK`) ;
//! - une suppression n'est pas suivie d'un rechargement forcé : le watch voit l'objet partir.

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Instant;

use futures::future::BoxFuture;
use k9s_kube::{ApiClient, ConfigFlags, Gvr, is_cluster_scoped, namespaced};
use k9s_tui::views::{
    DeleteRequest, DetailKind, DetailRequest, DetailResult, DetailSource, DetailsView, Pending,
};
use k9s_tui::{AppState, FlashLevel, Msg};
use kube::api::{
    Api, ApiResource, DeleteParams, DynamicObject, GroupVersionKind, PropagationPolicy,
};
use serde_json::Value;
use tokio::runtime::Handle;

use crate::app::{Controller, Session};

/// Ce que les vues demandent au cluster.
pub trait ClusterOps: Send + Sync {
    /// L'objet tel que le serveur le rend.
    fn get_object(&self, gvr: &Gvr, path: &str) -> BoxFuture<'static, Result<Value, String>>;
    /// `CanI(ns, gvr, n, [delete])`.
    fn can_delete(&self, gvr: &Gvr, path: &str) -> BoxFuture<'static, Result<bool, String>>;
    /// La suppression elle-même (sans `CanI`).
    fn delete(
        &self,
        gvr: &Gvr,
        path: &str,
        dp: DeleteParams,
    ) -> BoxFuture<'static, Result<(), String>>;
    /// Les flags kube de la session et le contexte actif, pour `kubectl`.
    fn kubectl_target(&self) -> (ConfigFlags, String);
}

/// Lance `kubectl` (bloquant).
pub trait DescribeRunner: Send + Sync {
    /// La sortie standard, ou le message d'erreur à afficher.
    ///
    /// # Errors
    /// Binaire introuvable, sortie non nulle (le texte de stderr).
    fn run(&self, args: &[String]) -> Result<String, String>;
}

/// Exécute une suppression demandée par la TUI.
pub trait Deleter {
    /// Lance la suppression ; les erreurs arrivent plus tard en flash.
    fn delete(&self, req: &DeleteRequest);
}

/// `kubectl describe` : `[describe, flags…, --context c, --kubeconfig k, <res.v.g>/<nom>, -n ns]`.
/// Les flags sont ceux de `runK` (`--as`, `--as-group`, `--insecure-skip-tls-verify`,
/// `--context`, `--kubeconfig`), plus ceux qui choisissent le cluster et l'utilisateur. Pas de
/// `--token` : un jeton dans la ligne de commande se lirait dans la liste des processus.
#[must_use]
pub fn describe_args(flags: &ConfigFlags, context: &str, gvr: &Gvr, path: &str) -> Vec<String> {
    kubectl_args("describe", flags, context, gvr, path)
}

/// `runK` (`exec.go:58`) : `[verbe, flags…, --context c, --kubeconfig k, <res.v.g>/<nom>, -n ns]`,
/// les flags de [`describe_args`] ; jamais `--token`.
#[must_use]
pub fn kubectl_args(
    verb: &str,
    flags: &ConfigFlags,
    context: &str,
    gvr: &Gvr,
    path: &str,
) -> Vec<String> {
    let mut a = vec![verb.to_owned()];
    let mut opt = |k: &str, v: &str| {
        if !v.is_empty() {
            a.push(k.to_owned());
            a.push(v.to_owned());
        }
    };
    opt("--as", &flags.impersonate);
    for g in &flags.impersonate_groups {
        opt("--as-group", g);
    }
    opt("--cluster", &flags.cluster);
    opt("--user", &flags.user);
    opt("--certificate-authority", &flags.certificate_authority);
    opt("--client-certificate", &flags.client_certificate);
    opt("--client-key", &flags.client_key);
    opt("--request-timeout", &flags.request_timeout);
    if flags.insecure {
        a.push("--insecure-skip-tls-verify".to_owned());
    }
    let mut opt = |k: &str, v: &str| {
        if !v.is_empty() {
            a.push(k.to_owned());
            a.push(v.to_owned());
        }
    };
    opt("--context", context);
    opt("--kubeconfig", &flags.kubeconfig);
    let (ns, n) = namespaced(path);
    a.push(gvr.fqn(n));
    if !ns.is_empty() && !is_cluster_scoped(ns) {
        a.push("-n".to_owned());
        a.push(ns.to_owned());
    }
    a
}

/// `DeleteOptions` d'une demande : propagation, délai de grâce.
#[must_use]
pub fn delete_params(req: &DeleteRequest) -> DeleteParams {
    let propagation_policy = req.propagation.as_deref().map(|p| match p {
        "Foreground" => PropagationPolicy::Foreground,
        "Orphan" => PropagationPolicy::Orphan,
        _ => PropagationPolicy::Background,
    });
    DeleteParams {
        propagation_policy,
        grace_period_seconds: req.grace.and_then(|g| u32::try_from(g).ok()),
        ..DeleteParams::default()
    }
}

/// `Generic.Delete` : `CanI` d'abord, puis la suppression.
///
/// # Errors
/// Refus, erreur d'API.
pub async fn delete_one(
    ops: &dyn ClusterOps,
    gvr: &Gvr,
    path: &str,
    dp: DeleteParams,
) -> Result<(), String> {
    if !ops.can_delete(gvr, path).await? {
        return Err(format!("user is not authorized to delete {path}"));
    }
    ops.delete(gvr, path, dp).await
}

/// `Generic.ToYAML` : l'objet relu, `kind`/`apiVersion` remplis s'ils manquent (ADR-022).
///
/// # Errors
/// Lecture ou rendu en échec.
pub async fn yaml(ops: &dyn ClusterOps, req: &DetailRequest) -> DetailResult {
    let mut o = ops.get_object(&req.gvr, &req.path).await?;
    let gv = req.gvr.gv();
    let api_version = if gv.group.is_empty() {
        gv.version.clone()
    } else {
        format!("{}/{}", gv.group, gv.version)
    };
    k9s_render::fill_type_meta(&mut o, &api_version, &req.kind_name);
    k9s_render::to_yaml(&o, req.managed).map_err(|e| format!("unable to marshal resource {e}"))
}

/// Réveille la boucle de l'UI quand un résultat arrive.
fn wake(tx: Option<&Sender<Msg>>) {
    if let Some(tx) = tx {
        let _ = tx.send(Msg::Tick(Instant::now()));
    }
}

/// La source des vues YAML et describe.
pub struct KubeDetails {
    ops: Arc<dyn ClusterOps>,
    runner: Arc<dyn DescribeRunner>,
    rt: Handle,
    tx: Option<Sender<Msg>>,
}

impl KubeDetails {
    /// Une source ; `tx` réveille la boucle quand un résultat arrive.
    #[must_use]
    pub fn new(
        ops: Arc<dyn ClusterOps>,
        runner: Arc<dyn DescribeRunner>,
        rt: Handle,
        tx: Option<Sender<Msg>>,
    ) -> Self {
        Self {
            ops,
            runner,
            rt,
            tx,
        }
    }
}

impl DetailSource for KubeDetails {
    fn fetch(&self, req: &DetailRequest) -> Pending {
        let p = Pending::new();
        let (out, tx, req) = (p.clone(), self.tx.clone(), req.clone());
        match req.kind {
            DetailKind::Yaml => {
                let ops = Arc::clone(&self.ops);
                self.rt.spawn(async move {
                    out.set(yaml(ops.as_ref(), &req).await);
                    wake(tx.as_ref());
                });
            }
            DetailKind::Describe => {
                let (flags, ctx) = self.ops.kubectl_target();
                let args = describe_args(&flags, &ctx, &req.gvr, &req.path);
                let runner = Arc::clone(&self.runner);
                self.rt.spawn_blocking(move || {
                    out.set(runner.run(&args));
                    wake(tx.as_ref());
                });
            }
        }
        p
    }
}

/// Le vrai `kubectl`, entrée standard fermée.
#[derive(Debug, Clone)]
pub struct Kubectl {
    /// Le binaire (`kubectl`, cherché dans le `PATH`).
    pub bin: String,
}

impl Default for Kubectl {
    fn default() -> Self {
        Self {
            bin: "kubectl".to_owned(),
        }
    }
}

impl DescribeRunner for Kubectl {
    fn run(&self, args: &[String]) -> Result<String, String> {
        let out = Command::new(&self.bin)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("kubectl describe failed: {e}"))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(if err.is_empty() {
            format!("kubectl describe failed: {}", out.status)
        } else {
            err
        })
    }
}

/// Le message d'une erreur kube : celui du serveur pour une erreur d'API.
fn kube_err(e: k9s_kube::Error) -> String {
    match e {
        k9s_kube::Error::Kube(kube::Error::Api(s)) => s.message,
        e => e.to_string(),
    }
}

/// Le cluster de la session.
pub struct KubeCluster {
    api: Arc<ApiClient>,
}

impl KubeCluster {
    /// Sur le client de la session.
    #[must_use]
    pub const fn new(api: Arc<ApiClient>) -> Self {
        Self { api }
    }
}

impl ClusterOps for KubeCluster {
    fn get_object(&self, gvr: &Gvr, path: &str) -> BoxFuture<'static, Result<Value, String>> {
        let (api, gvr, path) = (Arc::clone(&self.api), gvr.clone(), path.to_owned());
        Box::pin(async move {
            let client = api.dial().await.map_err(kube_err)?;
            k9s_kube::get_object(&client, &gvr, &path)
                .await
                .map_err(kube_err)
        })
    }

    fn can_delete(&self, gvr: &Gvr, path: &str) -> BoxFuture<'static, Result<bool, String>> {
        let (api, gvr, path) = (Arc::clone(&self.api), gvr.clone(), path.to_owned());
        Box::pin(async move {
            let (ns, n) = namespaced(&path);
            api.can_i(ns, &gvr, n, &[k9s_kube::verbs::DELETE])
                .await
                .map_err(kube_err)
        })
    }

    fn delete(
        &self,
        gvr: &Gvr,
        path: &str,
        dp: DeleteParams,
    ) -> BoxFuture<'static, Result<(), String>> {
        let (api, gvr, path) = (Arc::clone(&self.api), gvr.clone(), path.to_owned());
        Box::pin(async move {
            let client = api.dial().await.map_err(kube_err)?;
            let gvk = GroupVersionKind::gvk(gvr.g(), gvr.v(), "");
            let ar = ApiResource::from_gvk_with_plural(&gvk, gvr.r());
            let (ns, n) = namespaced(&path);
            if is_cluster_scoped(ns) || ns.is_empty() {
                let res: Api<DynamicObject> = Api::all_with(client, &ar);
                return res
                    .delete(n, &dp)
                    .await
                    .map(|_| ())
                    .map_err(|e| kube_err(e.into()));
            }
            let res: Api<DynamicObject> = Api::namespaced_with(client, ns, &ar);
            let timeout = api.with_config(k9s_kube::Config::call_timeout);
            match tokio::time::timeout(timeout, res.delete(n, &dp)).await {
                Ok(r) => r.map(|_| ()).map_err(|e| kube_err(e.into())),
                Err(_) => Err(k9s_kube::Error::Timeout(timeout).to_string()),
            }
        })
    }

    fn kubectl_target(&self) -> (ConfigFlags, String) {
        let flags = self.api.with_config(|c| c.flags().clone());
        (flags, self.api.active_context())
    }
}

/// Le vrai exécuteur : une tâche par objet, erreurs en flash.
pub struct KubeDeleter {
    ops: Arc<dyn ClusterOps>,
    rt: Handle,
    tx: Sender<Msg>,
}

impl KubeDeleter {
    /// Sur le cluster `ops` ; les erreurs partent par `tx`.
    #[must_use]
    pub fn new(ops: Arc<dyn ClusterOps>, rt: Handle, tx: Sender<Msg>) -> Self {
        Self { ops, rt, tx }
    }
}

impl Deleter for KubeDeleter {
    fn delete(&self, req: &DeleteRequest) {
        for path in &req.paths {
            let (ops, tx, gvr, path) = (
                Arc::clone(&self.ops),
                self.tx.clone(),
                req.gvr.clone(),
                path.clone(),
            );
            let (dp, kill) = (delete_params(req), req.kill);
            self.rt.spawn(async move {
                if let Err(e) = delete_one(ops.as_ref(), &gvr, &path, dp).await {
                    tracing::error!(gvr = %gvr, path, error = %e, "Delete failed");
                    // Go : accent grave orphelin dans `resourceDelete`, absent de `killCmd`.
                    let msg = if kill {
                        format!("Delete failed with {e}")
                    } else {
                        format!("Delete failed with `{e}")
                    };
                    let _ = tx.send(Msg::Flash(FlashLevel::Err, msg));
                }
            });
        }
    }
}

impl<S: Session> Controller<S> {
    /// `viewCmd` / `describeResource` : empile la vue, avec la config du moment.
    pub fn open_details(&mut self, st: &mut AppState, req: DetailRequest) {
        let Some(src) = self.details.clone() else {
            st.flash_mut().err("details are not available");
            return;
        };
        let settings = self.session.detail_settings();
        st.push_view(Box::new(DetailsView::new(req, settings, src)));
    }

    /// Exécute une suppression, jamais en lecture seule.
    pub fn delete(&mut self, st: &mut AppState, req: &DeleteRequest) {
        if self.session.read_only() {
            st.flash_mut().err("delete is disabled in read-only mode");
            return;
        }
        match &self.deleter {
            Some(d) => d.delete(req),
            None => st.flash_mut().err("delete is not available"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    /// Un cluster en mémoire : un objet à rendre, le droit de supprimer, et le journal des
    /// suppressions.
    struct Fake {
        object: Value,
        allowed: bool,
        deleted: Mutex<Vec<(String, String, DeleteParams)>>,
        flags: ConfigFlags,
    }

    impl Fake {
        fn new(object: Value) -> Self {
            Self {
                object,
                allowed: true,
                deleted: Mutex::default(),
                flags: ConfigFlags::default(),
            }
        }
    }

    impl ClusterOps for Fake {
        fn get_object(&self, _gvr: &Gvr, _path: &str) -> BoxFuture<'static, Result<Value, String>> {
            let o = self.object.clone();
            Box::pin(async move { Ok(o) })
        }

        fn can_delete(&self, _gvr: &Gvr, _path: &str) -> BoxFuture<'static, Result<bool, String>> {
            let ok = self.allowed;
            Box::pin(async move { Ok(ok) })
        }

        fn delete(
            &self,
            gvr: &Gvr,
            path: &str,
            dp: DeleteParams,
        ) -> BoxFuture<'static, Result<(), String>> {
            self.deleted
                .lock()
                .expect("journal")
                .push((gvr.to_string(), path.to_owned(), dp));
            Box::pin(async { Ok(()) })
        }

        fn kubectl_target(&self) -> (ConfigFlags, String) {
            (self.flags.clone(), "prod".to_owned())
        }
    }

    /// Un `kubectl` qui note ses arguments et répond `out`.
    struct Recorder {
        args: Mutex<Vec<Vec<String>>>,
        out: Result<String, String>,
    }

    impl DescribeRunner for Recorder {
        fn run(&self, args: &[String]) -> Result<String, String> {
            self.args.lock().expect("journal").push(args.to_vec());
            self.out.clone()
        }
    }

    fn strings(ss: &[&str]) -> Vec<String> {
        ss.iter().map(|s| (*s).to_owned()).collect()
    }

    fn wait(p: &Pending) -> DetailResult {
        for _ in 0..500 {
            if let Some(r) = p.take() {
                return r;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("pas de résultat")
    }

    fn req(kind: DetailKind, gvr: &str, path: &str, kind_name: &str) -> DetailRequest {
        DetailRequest {
            kind,
            gvr: Gvr::new(gvr),
            path: path.to_owned(),
            kind_name: kind_name.to_owned(),
            managed: false,
        }
    }

    #[test]
    fn arguments_de_kubectl_describe() {
        let pods = Gvr::new("v1/pods");
        assert_eq!(
            describe_args(&ConfigFlags::default(), "prod", &pods, "default/api"),
            strings(&["describe", "--context", "prod", "pods/api", "-n", "default"])
        );
        let flags = ConfigFlags {
            kubeconfig: "/tmp/kc".into(),
            impersonate: "jane".into(),
            impersonate_groups: strings(&["dev", "ops"]),
            insecure: true,
            cluster: "c1".into(),
            user: "u1".into(),
            bearer_token: "secret".into(),
            request_timeout: "5s".into(),
            ..ConfigFlags::default()
        };
        assert_eq!(
            describe_args(&flags, "prod", &Gvr::new("apps/v1/deployments"), "team/web"),
            strings(&[
                "describe",
                "--as",
                "jane",
                "--as-group",
                "dev",
                "--as-group",
                "ops",
                "--cluster",
                "c1",
                "--user",
                "u1",
                "--request-timeout",
                "5s",
                "--insecure-skip-tls-verify",
                "--context",
                "prod",
                "--kubeconfig",
                "/tmp/kc",
                "deployments.v1.apps/web",
                "-n",
                "team",
            ]),
            "jamais de --token"
        );
        assert_eq!(
            describe_args(&ConfigFlags::default(), "", &Gvr::new("v1/nodes"), "-/n1"),
            strings(&["describe", "nodes/n1"])
        );
    }

    #[test]
    fn describe_et_yaml_par_la_source() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .expect("runtime");
        let obj = json!({
            "metadata": {"name": "web", "namespace": "team", "managedFields": [{"manager": "m"}]},
            "spec": {"replicas": 2},
        });
        let ops = Arc::new(Fake::new(obj));
        let runner = Arc::new(Recorder {
            args: Mutex::default(),
            out: Ok("Name: web\n".to_owned()),
        });
        let src = KubeDetails::new(ops, runner.clone(), rt.handle().clone(), None);

        let p = src.fetch(&req(
            DetailKind::Describe,
            "apps/v1/deployments",
            "team/web",
            "Deployment",
        ));
        assert_eq!(wait(&p), Ok("Name: web\n".to_owned()));
        assert_eq!(
            runner.args.lock().expect("journal").as_slice(),
            [strings(&[
                "describe",
                "--context",
                "prod",
                "deployments.v1.apps/web",
                "-n",
                "team"
            ])]
        );

        // L'objet relu sans type : kind et apiVersion viennent du Gvr et de la discovery.
        let p = src.fetch(&req(
            DetailKind::Yaml,
            "apps/v1/deployments",
            "team/web",
            "Deployment",
        ));
        assert_eq!(
            wait(&p),
            Ok("apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: web\n  namespace: team\nspec:\n  replicas: 2\n".to_owned())
        );
        let mut r = req(DetailKind::Yaml, "v1/pods", "team/web", "");
        r.managed = true;
        let p = src.fetch(&r);
        assert!(
            wait(&p)
                .is_ok_and(|y| y.contains("managedFields:") && y.starts_with("apiVersion: v1\n"))
        );
    }

    #[test]
    fn erreurs_de_kubectl() {
        let dir = tempfile::tempdir().expect("tmp");
        let script = dir.path().join("kubectl");
        std::fs::write(&script, "#!/bin/sh\necho \"error: boom $1\" >&2\nexit 1\n")
            .expect("script");
        let mut perm = std::fs::metadata(&script).expect("meta").permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
        std::fs::set_permissions(&script, perm).expect("chmod");

        let k = Kubectl {
            bin: script.display().to_string(),
        };
        assert_eq!(
            k.run(&strings(&["describe"])),
            Err("error: boom describe".to_owned())
        );
        let missing = Kubectl {
            bin: dir.path().join("absent").display().to_string(),
        };
        let e = missing
            .run(&strings(&["describe"]))
            .expect_err("introuvable");
        assert!(e.starts_with("kubectl describe failed: "), "{e}");
    }

    #[test]
    fn suppression_can_i_puis_options() {
        let gvr = Gvr::new("v1/pods");
        let mut fake = Fake::new(json!({}));
        fake.allowed = false;
        let r =
            futures::executor::block_on(delete_one(&fake, &gvr, "ns/p", DeleteParams::default()));
        assert_eq!(r, Err("user is not authorized to delete ns/p".to_owned()));
        assert!(fake.deleted.lock().expect("journal").is_empty());

        fake.allowed = true;
        let base = DeleteRequest {
            gvr: gvr.clone(),
            paths: vec!["ns/p".into()],
            propagation: Some("Background".into()),
            grace: None,
            kill: false,
        };
        let cases = [
            (
                Some("Background"),
                None,
                Some(PropagationPolicy::Background),
                None,
            ),
            (
                Some("Foreground"),
                None,
                Some(PropagationPolicy::Foreground),
                None,
            ),
            (
                Some("Orphan"),
                Some(0),
                Some(PropagationPolicy::Orphan),
                Some(0),
            ),
            (None, Some(1), None, Some(1)),
        ];
        for (prop, grace, want_prop, want_grace) in cases {
            let r = DeleteRequest {
                propagation: prop.map(str::to_owned),
                grace,
                ..base.clone()
            };
            let dp = delete_params(&r);
            futures::executor::block_on(delete_one(&fake, &gvr, "ns/p", dp)).expect("supprimé");
            let (g, p, dp) = fake.deleted.lock().expect("journal").pop().expect("noté");
            assert_eq!((g.as_str(), p.as_str()), ("v1/pods", "ns/p"));
            assert_eq!(
                (dp.propagation_policy, dp.grace_period_seconds, dp.dry_run),
                (want_prop, want_grace, false)
            );
        }
    }
}
