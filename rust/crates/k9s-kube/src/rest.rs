//! `RestConfig` : l'équivalent du `rest.Config` de client-go calculé par k9s, puis sa traduction
//! en `kube::Config` (ADR-014 : gzip, délai de lecture court, User-Agent k9s).
//!
//! QPS et burst (50/100 chez k9s) sont gardés pour mémoire : kube-rs n'a pas de limiteur de débit
//! côté client, ils ne s'appliquent pas.

use std::collections::BTreeMap;
use std::time::Duration;

use http::HeaderValue;
use http::header::USER_AGENT;
use kube::config::{KubeConfigOptions, Kubeconfig, NamedAuthInfo, NamedCluster, NamedContext};
use serde_json::{Map, Value, json};

use crate::Error;

/// Délai de lecture d'une réponse (ADR-014) : une grosse liste peut bloquer sans fin sans lui.
pub const READ_TIMEOUT: Duration = Duration::from_secs(20);

/// Usurpation d'identité (`--as`, `--as-group`, ou `as*` du kubeconfig).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct Impersonate {
    pub user: String,
    pub uid: String,
    pub groups: Vec<String>,
    pub extra: BTreeMap<String, Vec<String>>,
}

/// La config de connexion à l'API server (`rest.Config`), champs vides = absents.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(missing_docs)]
pub struct RestConfig {
    pub host: String,
    pub user_agent: String,
    /// `--request-timeout` lu par `clientcmd.ParseTimeout`, en nanosecondes (0 = aucun).
    pub timeout_nanos: i64,
    /// Sans effet avec kube-rs (pas de limiteur client).
    pub qps: u32,
    /// Sans effet avec kube-rs (pas de limiteur client).
    pub burst: u32,
    pub insecure: bool,
    pub server_name: String,
    pub ca_file: String,
    /// Base64.
    pub ca_data: String,
    pub cert_file: String,
    /// Base64.
    pub cert_data: String,
    pub key_file: String,
    /// Base64.
    pub key_data: String,
    pub bearer_token: String,
    pub bearer_token_file: String,
    pub username: String,
    pub password: String,
    pub impersonate: Impersonate,
    /// Bloc `exec` du kubeconfig, tel quel.
    pub exec: Option<Value>,
    /// Bloc `auth-provider` du kubeconfig, tel quel.
    pub auth_provider: Option<Value>,
    pub disable_compression: bool,
    pub proxy_url: Option<String>,
}

impl RestConfig {
    /// Construit la `kube::Config` : TLS, identifiants, usurpation, proxy, User-Agent, et
    /// `read_timeout` d'ADR-014. `read_timeout = None` sert aux flux longs (logs), comme le
    /// `Timeout = 0` de `DialLogs` en Go.
    ///
    /// # Errors
    /// URL invalide, CA ou certificat illisible, commande exec mal décrite.
    pub async fn to_kube_config(
        &self,
        default_namespace: &str,
        read_timeout: Option<Duration>,
    ) -> Result<kube::Config, Error> {
        let mut cluster = Map::new();
        put(&mut cluster, "server", &self.host);
        put(&mut cluster, "tls-server-name", &self.server_name);
        put(&mut cluster, "certificate-authority", &self.ca_file);
        put(&mut cluster, "certificate-authority-data", &self.ca_data);
        if self.insecure {
            cluster.insert("insecure-skip-tls-verify".to_owned(), Value::Bool(true));
        }
        if self.disable_compression {
            cluster.insert("disable-compression".to_owned(), Value::Bool(true));
        }
        if let Some(p) = &self.proxy_url {
            put(&mut cluster, "proxy-url", p);
        }

        let mut user = Map::new();
        put(&mut user, "token", &self.bearer_token);
        put(&mut user, "client-certificate", &self.cert_file);
        put(&mut user, "client-certificate-data", &self.cert_data);
        put(&mut user, "client-key", &self.key_file);
        put(&mut user, "client-key-data", &self.key_data);
        put(&mut user, "username", &self.username);
        put(&mut user, "password", &self.password);
        put(&mut user, "as", &self.impersonate.user);
        put(&mut user, "as-uid", &self.impersonate.uid);
        if !self.impersonate.groups.is_empty() {
            user.insert("as-groups".to_owned(), json!(self.impersonate.groups));
        }
        if !self.impersonate.extra.is_empty() {
            user.insert("as-user-extra".to_owned(), json!(self.impersonate.extra));
        }
        if let Some(e) = &self.exec {
            user.insert("exec".to_owned(), e.clone());
        }
        if let Some(a) = &self.auth_provider {
            user.insert("auth-provider".to_owned(), a.clone());
        }

        let name = "k9s".to_owned();
        let kc = Kubeconfig {
            clusters: vec![NamedCluster {
                name: name.clone(),
                cluster: Some(from_map(cluster)?),
                ..Default::default()
            }],
            auth_infos: vec![NamedAuthInfo {
                name: name.clone(),
                auth_info: Some(from_map(user)?),
                ..Default::default()
            }],
            contexts: vec![NamedContext {
                name: name.clone(),
                context: Some(from_map(
                    json!({"cluster": name, "user": name, "namespace": default_namespace})
                        .as_object()
                        .cloned()
                        .unwrap_or_default(),
                )?),
                ..Default::default()
            }],
            current_context: Some(name),
            ..Default::default()
        };
        let mut cfg = kube::Config::from_custom_kubeconfig(kc, &KubeConfigOptions::default())
            .await
            .map_err(|e| Error::Config(e.to_string()))?;
        cfg.read_timeout = read_timeout;
        let ua =
            HeaderValue::from_str(&self.user_agent).map_err(|e| Error::Config(e.to_string()))?;
        cfg.headers.push((USER_AGENT, ua));
        Ok(cfg)
    }
}

fn put(m: &mut Map<String, Value>, k: &str, v: &str) {
    if !v.is_empty() {
        m.insert(k.to_owned(), Value::String(v.to_owned()));
    }
}

fn from_map<T: serde::de::DeserializeOwned>(m: Map<String, Value>) -> Result<T, Error> {
    serde_json::from_value(Value::Object(m)).map_err(|e| Error::Config(e.to_string()))
}
