//! Ce que le contrôleur lit et change hors de l'interface : la config k9s (namespace et vue
//! actifs, favoris) et le cluster (contextes, changement de contexte, droits, en-tête).
//!
//! Changement de contexte (`useContext` + `App.switchContext`) : la config du contexte quitté
//! est sauvée, tous les watchs s'arrêtent (`Registry::terminate`), le client change de contexte
//! (`ApiClient::switch_context`, sans jamais écrire le kubeconfig), puis la config du nouveau
//! contexte est activée. Sans `K9S_RS_WRITE_CONFIG=1` (ADR-025), « sauver » garde la config du
//! contexte en mémoire : rien n'est écrit, mais un contexte repris retrouve son état.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use k9s_config::config::Config;
use k9s_config::paths::Env;
use k9s_kube::{ApiClient, ConfigFlags, Gvr, LIST_ACCESS, NAMESPACE_ALL, known};
use k9s_tui::{ClusterMeta, Theme};
use k9s_watch::Registry;
use tokio::runtime::Handle;

use crate::command::Commands;
use crate::source::KubeSource;

/// Un contexte du kubeconfig (`render.NamedContext`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextInfo {
    /// Nom du contexte.
    pub name: String,
    /// Cluster.
    pub cluster: String,
    /// Utilisateur (`AuthInfo`).
    pub user: String,
    /// Namespace déclaré.
    pub namespace: String,
    /// Contexte courant du client (`IsCurrentContext`).
    pub current: bool,
}

/// Ce que le contrôleur lit et change dans la config k9s et le cluster.
pub trait Session {
    /// `ActiveNamespace`.
    fn active_namespace(&mut self) -> String;
    /// `SetActiveNamespace`.
    ///
    /// # Errors
    /// Message à afficher.
    fn set_active_namespace(&mut self, ns: &str) -> Result<(), String>;
    /// `ActiveView` (consomme `--command`).
    fn active_view(&mut self) -> String;
    /// `SetActiveView`.
    fn set_active_view(&mut self, line: &str);
    /// `Save(true)` ; `Ok(false)` si l'écriture est coupée (ADR-025 : gardée en mémoire).
    ///
    /// # Errors
    /// Message à afficher.
    fn save(&mut self) -> Result<bool, String>;
    /// `ActiveContextName`.
    fn active_context(&mut self) -> String;
    /// `FavNamespaces`.
    fn favorites(&mut self) -> Vec<String>;
    /// Les contextes du kubeconfig (`dao.Context.List`).
    ///
    /// # Errors
    /// Kubeconfig illisible.
    fn contexts(&mut self) -> Result<Vec<ContextInfo>, String>;
    /// `CanI(all, v1/namespaces, list)` : la touche `0` des favoris.
    fn can_list_all_namespaces(&mut self) -> bool;
    /// Les namespaces du cluster pour la complétion (`ValidNamespaceNames`), vide sans droit.
    fn namespaces(&mut self) -> BTreeSet<String>;
    /// `Conn().IsValidNamespace`.
    fn is_valid_namespace(&mut self, ns: &str) -> bool;
    /// `ConnectionOK`.
    fn connected(&mut self) -> bool;
    /// Change de contexte : sauve la config du contexte quitté, arrête tous les watchs,
    /// `Switch` du client, puis `Config.Reset` et `ActivateContext`. `ns` (le namespace de la
    /// ligne) remplace le namespace actif du nouveau contexte.
    ///
    /// # Errors
    /// Contexte inconnu, config du contexte illisible.
    fn switch_context(&mut self, name: &str, ns: Option<&str>) -> Result<(), String>;
    /// Alias et métadonnées du contexte actif (`command.Reset`, discovery).
    fn commands(&mut self) -> Commands;
    /// Le skin du contexte actif (`ReloadStyles`).
    fn theme(&mut self) -> Theme;
    /// L'en-tête du cluster (`clusterModel.Reset`).
    fn cluster_meta(&mut self) -> ClusterMeta;
    /// La config du logger et le dossier des screen dumps du contexte (vue des logs).
    fn log_settings(&mut self) -> k9s_tui::views::LogSettings {
        k9s_tui::views::LogSettings::default()
    }
    /// Plein écran, rafraîchissement auto et dossier des screen dumps (vues YAML et describe).
    fn detail_settings(&mut self) -> k9s_tui::views::DetailSettings {
        k9s_tui::views::DetailSettings::default()
    }
    /// `Config.IsReadOnly` : flag, config k9s ou config du contexte.
    fn read_only(&mut self) -> bool {
        false
    }
    /// `RefreshCustomJumps` : les sauts de `jumps.yaml`, relus à chaque vue ; aucun par défaut.
    fn custom_jumps(&mut self) -> k9s_config::jumps::CustomJumps {
        k9s_config::jumps::CustomJumps::new()
    }
    /// Les flags kube de la session et le contexte actif, pour `kubectl` (`runK`).
    fn kubectl_target(&mut self) -> (ConfigFlags, String) {
        (ConfigFlags::default(), self.active_context())
    }
    /// L'environnement du processus (`K9S_EDITOR`, `PATH`…), vide par défaut.
    fn env(&mut self) -> Arc<Env> {
        Arc::new(Env::new::<String, String>([], ""))
    }
    /// `clipboardWrite` : le texte au presse-papier, par l'outil que trouve [`Self::env`].
    ///
    /// # Errors
    /// Message à afficher.
    fn copy(&mut self, text: &str) -> Result<(), String> {
        crate::clipboard::write(&self.env(), text)
    }
    /// `k9s-rs.yaml` (ADR-039), relu à chaque vue ; vide par défaut.
    ///
    /// # Errors
    /// Fichier illisible, YAML invalide, clé inconnue.
    fn k9s_rs(&mut self) -> Result<k9s_config::k9s_rs::K9sRs, String> {
        Ok(k9s_config::k9s_rs::K9sRs::default())
    }
    /// `k8sEnv` (`helpers.go:75`) : `$CONTEXT`, `$CLUSTER`, `$USER`, `$GROUPS`, `$KUBECONFIG`
    /// pour les visionneuses externes. Par défaut : le contexte actif, le reste `n/a`.
    fn k8s_env(&mut self) -> k9s_cmd::Env {
        let (flags, context) = self.kubectl_target();
        let kubeconfig = if flags.kubeconfig.is_empty() {
            self.env().get("KUBECONFIG").to_owned()
        } else {
            flags.kubeconfig
        };
        crate::viewer::k8s_env(context, None, None, None, kubeconfig)
    }
}

/// La session sur la vraie config k9s et le vrai cluster.
pub struct ConfigSession {
    /// La config.
    pub config: Config,
    /// Le client du cluster.
    pub api: Arc<ApiClient>,
    /// Les watchs.
    pub registry: Registry,
    /// La source des navigateurs (Tables en cache, à oublier au changement de contexte).
    pub source: Rc<KubeSource>,
    /// Le runtime des appels au cluster.
    pub rt: Handle,
}

impl std::fmt::Debug for ConfigSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigSession")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl ConfigSession {
    fn switch(&mut self, name: &str, ns: Option<&str>) -> Result<(), String> {
        if let Err(e) = self.config.save(true) {
            tracing::error!(error = %e, "Fail to save config to disk");
        }
        self.registry.terminate();
        self.source.reset();
        if let Err(e) = self.rt.block_on(self.api.switch_context(name)) {
            // Le client a changé de contexte mais le cluster ne répond pas (`no connection to
            // cached dial`) : on suit, le contrôleur montrera la vue des contextes. Sinon (contexte
            // inconnu), rien n'a changé.
            if self.api.active_context() != name {
                return Err(e.to_string());
            }
            tracing::warn!(context = name, error = %e, "Context switched without connection");
        }
        self.config.reset();
        let ct = self
            .config
            .activate_context(name)
            .map_err(|e| e.to_string())?;
        if let Some(ns) = ns {
            ns.clone_into(&mut ct.namespace_mut().active);
        }
        Ok(())
    }
}

impl Session for ConfigSession {
    fn log_settings(&mut self) -> k9s_tui::views::LogSettings {
        let dumps = self.config.rt.locations.dumps_dir.clone();
        k9s_tui::views::LogSettings {
            logger: self.config.k9s.logger.clone(),
            full_screen: self.config.k9s.ui.defaults_to_full_screen,
            dumps_dir: self.config.k9s.context_screen_dump_dir(&dumps),
        }
    }

    fn detail_settings(&mut self) -> k9s_tui::views::DetailSettings {
        let dumps = self.config.rt.locations.dumps_dir.clone();
        k9s_tui::views::DetailSettings {
            full_screen: self.config.k9s.ui.defaults_to_full_screen,
            auto_refresh: self.config.k9s.live_view_auto_refresh,
            dumps_dir: self.config.k9s.context_screen_dump_dir(&dumps),
            read_only: self.config.k9s.is_read_only(),
        }
    }

    fn read_only(&mut self) -> bool {
        self.config.k9s.is_read_only()
    }

    fn custom_jumps(&mut self) -> k9s_config::jumps::CustomJumps {
        let mut j = k9s_config::jumps::CustomJumps::new();
        let rt = &self.config.rt;
        if let Err(e) = j.load(&rt.locations.jumps_file, &rt.validator) {
            tracing::warn!(error = %e, "CustomJumps load failed");
        }
        j
    }

    fn kubectl_target(&mut self) -> (ConfigFlags, String) {
        let flags = self.api.with_config(|c| c.flags().clone());
        (flags, self.api.active_context())
    }

    fn env(&mut self) -> Arc<Env> {
        Arc::clone(&self.config.rt.env)
    }

    fn k9s_rs(&mut self) -> Result<k9s_config::k9s_rs::K9sRs, String> {
        k9s_config::k9s_rs::K9sRs::load(&self.config.rt.locations.k9s_rs_file())
            .map_err(|e| e.to_string())
    }

    fn k8s_env(&mut self) -> k9s_cmd::Env {
        let env_kc = self.config.rt.env.get("KUBECONFIG").to_owned();
        self.api.with_config(|c| {
            let kubeconfig = if c.flags().kubeconfig.is_empty() {
                env_kc
            } else {
                c.flags().kubeconfig.clone()
            };
            crate::viewer::k8s_env(
                c.current_context_name()
                    .unwrap_or_else(|_| k9s_render::NA_VALUE.to_owned()),
                c.current_cluster_name().ok(),
                c.current_user_name().ok(),
                c.current_group_names().ok(),
                kubeconfig,
            )
        })
    }

    fn active_namespace(&mut self) -> String {
        self.config.active_namespace()
    }

    fn set_active_namespace(&mut self, ns: &str) -> Result<(), String> {
        self.config
            .set_active_namespace(ns)
            .map_err(|e| e.to_string())
    }

    fn active_view(&mut self) -> String {
        self.config.active_view()
    }

    fn set_active_view(&mut self, line: &str) {
        self.config.set_active_view(line);
    }

    fn save(&mut self) -> Result<bool, String> {
        self.config.save(true).map_err(|e| e.to_string())?;
        Ok(self.config.rt.write)
    }

    fn active_context(&mut self) -> String {
        self.config.k9s.active_context_name().to_owned()
    }

    fn favorites(&mut self) -> Vec<String> {
        self.config.fav_namespaces()
    }

    fn contexts(&mut self) -> Result<Vec<ContextInfo>, String> {
        let current = self.api.active_context();
        let cc = self
            .api
            .with_config(k9s_kube::Config::contexts)
            .map_err(|e| e.to_string())?;
        Ok(cc
            .into_iter()
            .map(|(name, c)| ContextInfo {
                current: name == current,
                name,
                cluster: c.cluster,
                user: c.user,
                namespace: c.namespace,
            })
            .collect())
    }

    fn can_list_all_namespaces(&mut self) -> bool {
        if !self.api.connection_ok() {
            return false;
        }
        let ns = Gvr::new(known::NS);
        self.rt
            .block_on(self.api.can_i(NAMESPACE_ALL, &ns, "", LIST_ACCESS))
            .unwrap_or(false)
    }

    fn namespaces(&mut self) -> BTreeSet<String> {
        if !self.api.connection_ok() {
            return BTreeSet::new();
        }
        self.rt
            .block_on(self.api.valid_namespace_names())
            .unwrap_or_default()
    }

    fn is_valid_namespace(&mut self, ns: &str) -> bool {
        self.rt.block_on(self.api.is_valid_namespace(ns))
    }

    fn connected(&mut self) -> bool {
        self.api.connection_ok()
    }

    fn switch_context(&mut self, name: &str, ns: Option<&str>) -> Result<(), String> {
        self.config.k9s.toggle_context_switch(true);
        let res = self.switch(name, ns);
        self.config.k9s.toggle_context_switch(false);
        res
    }

    fn commands(&mut self) -> Commands {
        let validator = Arc::clone(&self.config.rt.validator);
        crate::boot::commands(&self.api, &self.rt, &mut self.config, &validator)
    }

    fn theme(&mut self) -> Theme {
        let rt = self.config.rt.clone();
        crate::boot::theme(&self.config, &rt.env, &rt.locations, &rt.validator)
    }

    fn cluster_meta(&mut self) -> ClusterMeta {
        self.rt.block_on(crate::boot::cluster_meta(&self.api))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use k9s_config::config::{KubeFlags, Runtime as CfgRuntime};
    use k9s_config::paths::{Env, Locations};
    use k9s_config::schema::Validator;
    use k9s_kube::{ConfigFlags, DialFuture, Dialer, Error, KubeEnv, RestConfig};

    use super::*;
    use crate::boot::Kube;

    /// Aucun cluster en test : toute connexion échoue tout de suite.
    struct NoCluster;

    impl Dialer for NoCluster {
        fn dial<'a>(
            &'a self,
            _rc: &'a RestConfig,
            _default_ns: &'a str,
            _read_timeout: Option<Duration>,
        ) -> DialFuture<'a> {
            Box::pin(async { Err(Error::Connection("no cluster in tests".to_owned())) })
        }
    }

    const KUBECONFIG: &str = "apiVersion: v1
kind: Config
current-context: prod
clusters:
- name: prod-cl
  cluster: {server: 'https://127.0.0.1:1'}
- name: dev-cl
  cluster: {server: 'https://127.0.0.1:1'}
contexts:
- name: prod
  context: {cluster: prod-cl, user: u}
- name: dev
  context: {cluster: dev-cl, user: u, namespace: dev-ns}
users:
- name: u
  user: {token: t}
";

    fn files(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(files(&p));
            } else {
                out.push(p.display().to_string());
            }
        }
        out
    }

    /// `useContext` sur la vraie config et le vrai client, sans cluster : les watchs
    /// s'arrêtent, le client change de contexte, l'état du contexte quitté est gardé en mémoire,
    /// et rien n'est écrit (ni config k9s, ni kubeconfig) sans `K9S_RS_WRITE_CONFIG` (ADR-025).
    #[test]
    fn changement_de_contexte_sans_ecriture() {
        let tmp = tempfile::tempdir().expect("tmp");
        let root = tmp.path().display().to_string();
        let kubeconfig = tmp.path().join("kubeconfig");
        std::fs::write(&kubeconfig, KUBECONFIG).expect("kubeconfig");
        let tokio_rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let rt = tokio_rt.handle().clone();

        let kenv = KubeEnv {
            kubeconfig: None,
            home: Some(tmp.path().join("home")),
            kubernetes_master: None,
            kube_cache_dir: Some(tmp.path().join("kube-cache")),
            cwd: None,
        };
        let flags = ConfigFlags {
            kubeconfig: kubeconfig.display().to_string(),
            ..ConfigFlags::default()
        };
        let kcfg = k9s_kube::Config::with_env(flags, kenv, "test");
        let api = Arc::new(ApiClient::new(kcfg, Arc::new(NoCluster)));
        let kube = Arc::new(Kube {
            api: Arc::clone(&api),
            rt: rt.clone(),
        });
        let env = Env::new(
            [
                ("HOME", format!("{root}/home")),
                ("K9S_CONFIG_DIR", format!("{root}/k9s")),
                ("XDG_CONFIG_HOME", format!("{root}/xdg/config")),
                ("XDG_DATA_HOME", format!("{root}/xdg/data")),
                ("XDG_STATE_HOME", format!("{root}/xdg/state")),
                ("XDG_CACHE_HOME", format!("{root}/xdg/cache")),
            ],
            "tester",
        );
        let loc = Locations::resolve(&env);
        let mut config = Config::new(CfgRuntime {
            locations: Arc::new(loc),
            env: Arc::new(env),
            validator: Arc::new(Validator::new().expect("schémas")),
            kube: kube.clone(),
            conn: Some(kube),
            write: false,
        });
        config
            .refine(Some(&mut KubeFlags::default()), None)
            .expect("refine");
        let registry = Registry::new(Arc::clone(&api), rt.clone());
        let source = Rc::new(KubeSource::new(registry.clone(), rt.clone()));
        let mut s = ConfigSession {
            config,
            api: Arc::clone(&api),
            registry: registry.clone(),
            source,
            rt,
        };
        assert_eq!(s.active_context(), "prod");
        s.set_active_namespace("team").expect("ns");
        s.set_active_view("dp team");
        let _ = registry.list(&Gvr::new(known::POD), "team", None);
        assert_eq!(registry.keys().len(), 1, "un store démarré");

        s.switch_context("dev", None).expect("dev");
        assert!(registry.keys().is_empty(), "tous les watchs arrêtés");
        assert_eq!(
            api.active_context(),
            "dev",
            "le client a changé de contexte"
        );
        assert_eq!(s.active_context(), "dev");
        assert_eq!(s.active_namespace(), "dev-ns", "namespace du kubeconfig");
        assert!(!s.connected(), "pas de cluster derrière");
        assert!(s.namespaces().is_empty());
        assert!(!s.can_list_all_namespaces());
        let names: Vec<(String, bool)> = s
            .contexts()
            .expect("contextes")
            .into_iter()
            .map(|c| (c.name, c.current))
            .collect();
        assert_eq!(
            names,
            [("dev".to_owned(), true), ("prod".to_owned(), false)]
        );

        s.switch_context("prod", None).expect("prod");
        assert_eq!(
            s.active_namespace(),
            "team",
            "état de prod repris de la mémoire"
        );
        assert_eq!(s.active_view(), "dp team");

        let err = s.switch_context("nope", None).expect_err("inconnu");
        assert!(err.contains("does not exist"), "{err}");
        assert_eq!(s.active_context(), "prod");

        s.switch_context("dev", Some("other")).expect("dev");
        assert_eq!(
            s.active_namespace(),
            "other",
            "namespace de la ligne `@dev`"
        );

        assert_eq!(s.save(), Ok(false), "écriture coupée");
        for d in ["k9s", "xdg/config", "xdg/data", "xdg/state", "home"] {
            assert!(
                files(&tmp.path().join(d)).is_empty(),
                "rien d'écrit sous {d} : {:?}",
                files(&tmp.path().join(d))
            );
        }
        assert_eq!(
            std::fs::read_to_string(&kubeconfig).expect("kubeconfig"),
            KUBECONFIG,
            "le kubeconfig n'est jamais modifié"
        );
        drop(s);
        tokio_rt.shutdown_timeout(Duration::from_secs(1));
    }
}
