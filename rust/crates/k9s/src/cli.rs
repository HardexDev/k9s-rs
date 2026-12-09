//! La ligne de commande (`cmd/root.go`, `cmd/version.go`, `cmd/info.go`) : mêmes flags que k9s,
//! mêmes noms (y compris `--logLevel` et `--logFile` en camelCase).

use clap::{ArgAction, Parser, Subcommand};
use k9s_config::config::KubeFlags;
use k9s_config::k9s::{DEFAULT_LOG_LEVEL, DEFAULT_REFRESH_RATE, Flags};
use k9s_kube::ConfigFlags;

/// `shortAppDesc`.
const SHORT_APP_DESC: &str = "A graphical CLI for your Kubernetes cluster management.";
/// `longAppDesc`.
const LONG_APP_DESC: &str = "K9s is a CLI to view and manage your Kubernetes clusters.";

/// Les arguments de `k9s-rs`.
#[derive(Debug, Clone, PartialEq, Parser)]
#[command(name = "k9s-rs", about = SHORT_APP_DESC, long_about = LONG_APP_DESC)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "un champ par flag booléen de k9s, comme cobra"
)]
pub struct Cli {
    /// Sous-commande.
    #[command(subcommand)]
    pub command: Option<Sub>,

    /// Specify the default refresh rate as a float (sec)
    #[arg(short = 'r', long = "refresh", default_value_t = DEFAULT_REFRESH_RATE)]
    pub refresh: f32,
    /// Specify a log level (error, warn, info, debug)
    #[arg(short = 'l', long = "logLevel", default_value = DEFAULT_LOG_LEVEL)]
    pub log_level: String,
    /// Specify the log file
    #[arg(long = "logFile")]
    pub log_file: Option<String>,
    /// Turn K9s header off
    #[arg(long)]
    pub headless: bool,
    /// Turn K9s logo off
    #[arg(long)]
    pub logoless: bool,
    /// Turn K9s crumbs off
    #[arg(long)]
    pub crumbsless: bool,
    /// Turn K9s splash screen off
    #[arg(long)]
    pub splashless: bool,
    /// Invert skin (dark to light, light to dark), preserving colors
    #[arg(long)]
    pub invert: bool,
    /// Launch K9s in all namespaces
    #[arg(short = 'A', long = "all-namespaces")]
    pub all_namespaces: bool,
    /// Overrides the default resource to load when the application launches
    #[arg(short = 'c', long = "command", default_value = "")]
    pub command_line: String,
    /// Sets readOnly mode by overriding readOnly configuration setting
    #[arg(long)]
    pub readonly: bool,
    /// Sets write mode by overriding the readOnly configuration setting
    #[arg(long)]
    pub write: bool,
    /// Sets a path to a dir for a screen dumps
    #[arg(long = "screen-dump-dir", default_value = "")]
    pub screen_dump_dir: String,

    /// Path to the kubeconfig file to use for CLI requests
    #[arg(long, default_value = "")]
    pub kubeconfig: String,
    /// The length of time to wait before giving up on a single server request
    #[arg(long = "request-timeout", default_value = "")]
    pub request_timeout: String,
    /// The name of the kubeconfig context to use
    #[arg(long, default_value = "")]
    pub context: String,
    /// The name of the kubeconfig cluster to use
    #[arg(long, default_value = "")]
    pub cluster: String,
    /// The name of the kubeconfig user to use
    #[arg(long, default_value = "")]
    pub user: String,
    /// If present, the namespace scope for this CLI request
    #[arg(short = 'n', long, default_value = "")]
    pub namespace: String,
    /// Username to impersonate for the operation
    #[arg(long = "as", default_value = "")]
    pub impersonate: String,
    /// Group to impersonate for the operation
    #[arg(long = "as-group", action = ArgAction::Append)]
    pub impersonate_groups: Vec<String>,
    /// If true, the server's caCertFile will not be checked for validity
    #[arg(long = "insecure-skip-tls-verify")]
    pub insecure: bool,
    /// Path to a cert file for the certificate authority
    #[arg(long = "certificate-authority", default_value = "")]
    pub certificate_authority: String,
    /// Path to a client key file for TLS
    #[arg(long = "client-key", default_value = "")]
    pub client_key: String,
    /// Path to a client certificate file for TLS
    #[arg(long = "client-certificate", default_value = "")]
    pub client_certificate: String,
    /// Bearer token for authentication to the API server
    #[arg(long, default_value = "")]
    pub token: String,
}

/// Les sous-commandes.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Sub {
    /// Print version/build info
    Version {
        /// Prints K9s version info in short format
        #[arg(short, long)]
        short: bool,
    },
    /// List K9s configurations info
    Info,
}

impl Cli {
    /// Les flags k9s (`config.Flags`), tels que cobra les remplit : tous posés, `log_file` par
    /// défaut au fichier de logs des emplacements.
    #[must_use]
    pub fn k9s_flags(&self, default_log_file: &str) -> Flags {
        Flags {
            refresh_rate: Some(self.refresh),
            log_level: Some(self.log_level.clone()),
            log_file: Some(
                self.log_file
                    .clone()
                    .unwrap_or_else(|| default_log_file.to_owned()),
            ),
            headless: Some(self.headless),
            logoless: Some(self.logoless),
            command: Some(self.command_line.clone()),
            all_namespaces: Some(self.all_namespaces),
            read_only: Some(self.readonly),
            write: Some(self.write),
            crumbsless: Some(self.crumbsless),
            splashless: Some(self.splashless),
            invert: Some(self.invert),
            screen_dump_dir: Some(self.screen_dump_dir.clone()),
        }
    }

    /// Les flags kubectl lus par `Config.Refine`.
    #[must_use]
    pub fn kube_flags(&self) -> KubeFlags {
        let opt = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        KubeFlags {
            timeout: opt(&self.request_timeout),
            context: opt(&self.context),
            namespace: opt(&self.namespace),
        }
    }

    /// Les flags du client kube (`genericclioptions.ConfigFlags`).
    #[must_use]
    pub fn config_flags(&self) -> ConfigFlags {
        ConfigFlags {
            kubeconfig: self.kubeconfig.clone(),
            context: self.context.clone(),
            cluster: self.cluster.clone(),
            user: self.user.clone(),
            namespace: self.namespace.clone(),
            impersonate: self.impersonate.clone(),
            impersonate_groups: self.impersonate_groups.clone(),
            insecure: self.insecure,
            certificate_authority: self.certificate_authority.clone(),
            client_key: self.client_key.clone(),
            client_certificate: self.client_certificate.clone(),
            bearer_token: self.token.clone(),
            request_timeout: self.request_timeout.clone(),
        }
    }
}

/// `ui.LogoSmall`, avec « RS » (ADR-040).
const LOGO_SMALL: [&str; 6] = k9s_tui::app::LOGO_SMALL;

/// `printLogo` (sans couleur quand `cyan` est faux).
fn logo(cyan: bool) -> String {
    let mut out = String::new();
    for l in LOGO_SMALL {
        out.push_str(&paint(l, cyan));
        out.push('\n');
    }
    out.push('\n');
    out
}

/// `color.Colorize(s, color.Cyan)`.
fn paint(s: &str, cyan: bool) -> String {
    if cyan {
        format!("\x1b[36m{s}\x1b[0m")
    } else {
        s.to_owned()
    }
}

/// `printTuple` : comme en Go, la largeur compte les octets des codes couleur.
fn tuple(width: usize, section: &str, value: &str, cyan: bool) -> String {
    if cyan {
        let s = paint(&format!("{section}:"), true);
        format!("{s:<width$} {value}\n")
    } else {
        format!("{section:<width$} {value}\n")
    }
}

/// `printVersion`.
#[must_use]
pub fn version_text(short: bool, version: &str, commit: &str, date: &str) -> String {
    let mut out = if short { String::new() } else { logo(true) };
    for (s, v) in [("Version", version), ("Commit", commit), ("Date", date)] {
        out.push_str(&tuple(20, s, v, !short));
    }
    out
}

/// `printInfo` : les emplacements des fichiers.
#[must_use]
pub fn info_text(version: &str, rows: &[(&str, &str)]) -> String {
    let mut out = logo(true);
    out.push_str(&tuple(27, "Version", version, true));
    for (s, v) in rows {
        out.push_str(&tuple(27, s, v, true));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        let mut all = vec!["k9s-rs"];
        all.extend_from_slice(args);
        Cli::try_parse_from(all).expect("arguments valides")
    }

    #[test]
    fn valeurs_par_defaut_comme_cobra() {
        let c = parse(&[]);
        assert_eq!(c.command, None);
        let f = c.k9s_flags("/logs/k9s.log");
        assert_eq!(f.refresh_rate, Some(2.0));
        assert_eq!(f.log_level.as_deref(), Some("info"));
        assert_eq!(f.log_file.as_deref(), Some("/logs/k9s.log"));
        assert_eq!(f.headless, Some(false));
        assert_eq!(f.command.as_deref(), Some(""));
        assert_eq!(f.screen_dump_dir.as_deref(), Some(""));
        assert_eq!(c.kube_flags(), KubeFlags::default());
        assert_eq!(c.config_flags(), ConfigFlags::default());
    }

    #[test]
    fn flags_k9s() {
        let c = parse(&[
            "-r",
            "5",
            "-l",
            "debug",
            "--logFile",
            "/tmp/x.log",
            "--headless",
            "--logoless",
            "--crumbsless",
            "--splashless",
            "--invert",
            "-A",
            "-c",
            "dp kube-system",
            "--readonly",
            "--write",
            "--screen-dump-dir",
            "/d",
        ]);
        let f = c.k9s_flags("ignoré");
        assert_eq!(f.refresh_rate, Some(5.0));
        assert_eq!(f.log_level.as_deref(), Some("debug"));
        assert_eq!(f.log_file.as_deref(), Some("/tmp/x.log"));
        for b in [
            f.headless,
            f.logoless,
            f.crumbsless,
            f.splashless,
            f.invert,
            f.all_namespaces,
            f.read_only,
            f.write,
        ] {
            assert_eq!(b, Some(true));
        }
        assert_eq!(f.command.as_deref(), Some("dp kube-system"));
        assert_eq!(f.screen_dump_dir.as_deref(), Some("/d"));
    }

    #[test]
    fn flags_kubectl() {
        let c = parse(&[
            "--kubeconfig",
            "/k",
            "--request-timeout",
            "5s",
            "--context",
            "ctx",
            "--cluster",
            "cl",
            "--user",
            "u",
            "-n",
            "ns",
            "--as",
            "bob",
            "--as-group",
            "g1",
            "--as-group",
            "g2",
            "--insecure-skip-tls-verify",
            "--certificate-authority",
            "/ca",
            "--client-key",
            "/key",
            "--client-certificate",
            "/cert",
            "--token",
            "t",
        ]);
        let k = c.config_flags();
        assert_eq!(k.kubeconfig, "/k");
        assert_eq!(k.request_timeout, "5s");
        assert_eq!(k.context, "ctx");
        assert_eq!(k.cluster, "cl");
        assert_eq!(k.user, "u");
        assert_eq!(k.namespace, "ns");
        assert_eq!(k.impersonate, "bob");
        assert_eq!(k.impersonate_groups, ["g1", "g2"]);
        assert!(k.insecure);
        assert_eq!(k.certificate_authority, "/ca");
        assert_eq!(k.client_key, "/key");
        assert_eq!(k.client_certificate, "/cert");
        assert_eq!(k.bearer_token, "t");
        let kf = c.kube_flags();
        assert_eq!(kf.timeout.as_deref(), Some("5s"));
        assert_eq!(kf.context.as_deref(), Some("ctx"));
        assert_eq!(kf.namespace.as_deref(), Some("ns"));
    }

    #[test]
    fn sous_commandes() {
        assert_eq!(
            parse(&["version"]).command,
            Some(Sub::Version { short: false })
        );
        assert_eq!(
            parse(&["version", "-s"]).command,
            Some(Sub::Version { short: true })
        );
        assert_eq!(parse(&["info"]).command, Some(Sub::Info));
        assert!(Cli::try_parse_from(["k9s-rs", "--nope"]).is_err());
        assert!(Cli::try_parse_from(["k9s-rs", "-r", "abc"]).is_err());
    }

    #[test]
    fn texte_de_version() {
        let s = version_text(true, "0.1.0", "dev", "n/a");
        assert_eq!(
            s,
            "Version              0.1.0\nCommit               dev\nDate                 n/a\n"
        );
        let l = version_text(false, "0.1.0", "dev", "n/a");
        assert!(l.contains("\x1b[36mVersion:\x1b[0m"));
        assert!(l.starts_with("\x1b[36m ____"));
    }
}
