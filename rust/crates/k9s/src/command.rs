//! L'interprétation d'une ligne `:` (`internal/view/command.go`, `Command.run`) : commandes
//! spéciales, puis résolution des alias vers une ressource et ses arguments.
//!
//! Portés : `:q`, `:help`, `:aliases [/filtre]`, `:ns <nom>` (pods du namespace), `:ctx`
//! (vue des contextes), `:ctx <nom>` (changement de contexte), `:cow <texte>`, et
//! `:<ressource> [ns] [/filtre] [-f flou] [labels] [@contexte]`. Non portés (tickets suivants) :
//! `:xray`, `:dir`, `:can`, et les autres vues des pseudo-ressources k9s.
//!
//! Comme `Command.run` : l'erreur d'une commande spéciale (`specialCmd`) part en flash
//! ([`Action::Flash`]), les autres (`` `x` command not found ``…) dans la boîte d'erreur
//! (`gotoResource`, `app.go:791`).

use k9s_cmd::Interpreter;
use k9s_config::alias::Aliases;
use k9s_kube::{Gvr, known};
use k9s_tui::views::Spec;

use crate::meta::Metas;

/// Ce que demande une ligne.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// `:q` (déjà traité par l'application, sauf en `-c`).
    Quit,
    /// `:help`.
    Help,
    /// `:aliases`, avec son filtre.
    Aliases {
        /// Le filtre `/`.
        filter: String,
    },
    /// Un navigateur de ressource.
    Browse(Box<Browse>),
    /// `:ctx` : la vue des contextes.
    Contexts,
    /// `:ctx <nom>` : changement de contexte (`useContext`).
    UseContext(String),
    /// `:cow <texte>` : la vache qui parle (`cowCmd`, une boîte d'erreur).
    Cow(String),
    /// Erreur d'une commande spéciale (`specialCmd`) : un flash, pas la boîte d'erreur.
    Flash(String),
}

/// Un navigateur à ouvrir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Browse {
    /// Ce qu'il affiche.
    pub spec: Spec,
    /// La ligne normalisée, pour l'historique et la vue active (`p.GetLine()`).
    pub line: String,
    /// Le namespace devient l'actif (`switchNS`) : ressources namespacées seulement.
    pub switch_ns: Option<String>,
    /// `@contexte` : la commande s'exécute dans ce contexte (`HasContext`).
    pub context: Option<String>,
    /// Le namespace donné sur la ligne (`NSArg`), pour le contexte visé par `@`.
    pub ns_arg: Option<String>,
}

/// Les alias et les métadonnées des ressources (`view.Command`).
#[derive(Debug, Clone, Default)]
pub struct Commands {
    /// Les alias (`dao.Alias`).
    pub aliases: Aliases,
    /// Les métadonnées.
    pub metas: Metas,
}

/// Message d'une commande non portée.
fn not_ported(what: &str) -> String {
    format!("`{what}` is not ported to k9s-rs yet")
}

impl Commands {
    /// `Command.run`, sans effet de bord : `active_ns` est le namespace actif de la config.
    ///
    /// # Errors
    /// Le message d'erreur à afficher en flash (`` `x` command not found ``…).
    pub fn interpret(&self, line: &str, active_ns: &str) -> Result<Action, String> {
        let mut p = Interpreter::new(line);
        if let Some(a) = special(&mut p)? {
            return Ok(a);
        }
        let Some(gvr) = self.aliases.resolve(&mut p, |g| Gvr::new(g).is_k8s_res()) else {
            return Err(format!("`{}` command not found", p.cmd()));
        };
        let me = p.clone();
        p.merge(&me);
        if gvr == known::CT {
            return Ok(Action::Contexts);
        }
        let Some(meta) = self.metas.get(&gvr) else {
            return Err(format!("no resource meta defined for {gvr:?}"));
        };
        if !meta.is_k8s() {
            return Err(not_ported(&gvr));
        }
        let context = p.has_context().map(str::to_owned);
        let ns_arg = p.ns_arg().map(str::to_owned);

        let mut ns = p.ns_arg().unwrap_or(active_ns).to_owned();
        let switch_ns = if meta.namespaced {
            p.switch_ns(&ns);
            Some(ns.clone())
        } else {
            p.clear_ns();
            ns.clear();
            None
        };

        let mut filter = String::new();
        if let Some(f) = p.filter_arg() {
            f.clone_into(&mut filter);
        }
        if let Some(f) = p.fuzzy_arg() {
            filter = format!("-f {f}");
        }
        // `SetLabelSelector(sel, false)` ajoute le texte du sélecteur au tampon du filtre.
        let labels = match p.labels_selector() {
            Ok(sel) if !sel.is_empty() => {
                filter.push_str(&sel.to_string());
                Some(sel)
            }
            Ok(_) => None,
            Err(e) => {
                tracing::error!(error = %e, "Unable to grok labels selector");
                None
            }
        };
        let spec = Spec {
            gvr: Gvr::new(&gvr),
            kind: meta.kind.clone(),
            namespaced: meta.namespaced,
            ns,
            filter,
            labels,
            path: None,
            fields: None,
            verbs: meta.verbs.clone(),
            k9s_meta: meta.is_k9s(),
            instance: None,
        };
        Ok(Action::Browse(Box::new(Browse {
            spec,
            line: p.line().to_owned(),
            switch_ns,
            context,
            ns_arg,
        })))
    }

    /// Les lignes de la vue des alias (`dao.Alias.List` + `render.Alias`) : une par GVR, ses
    /// alias triés et séparés par une espace.
    #[must_use]
    pub fn alias_rows(&self) -> Vec<k9s_render::Row> {
        self.aliases
            .short_names()
            .into_iter()
            .map(|(gvr, mut aa)| {
                aa.sort();
                let g = Gvr::new(&gvr);
                let fields = vec![
                    g.r().to_owned(),
                    g.g().to_owned(),
                    g.v().to_owned(),
                    aa.join(" "),
                ];
                k9s_render::Row::new(gvr, fields)
            })
            .collect()
    }

    /// Les noms proposés par la barre `:` (`suggestCommand`) : tous les alias.
    #[must_use]
    pub fn completions(&self) -> Vec<String> {
        self.aliases.short_names().into_values().flatten().collect()
    }
}

/// La ligne retenue comme vue active : sans ses `@contexte` (`contextRX`, `\s+@([\w-]+)`).
#[must_use]
pub fn active_view_line(line: &str) -> String {
    let is_space = |b: u8| matches!(b, b'\t' | b'\n' | b'\x0C' | b'\r' | b' ');
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let bb = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let (mut i, mut copied) = (0, 0);
    while i < bb.len() {
        if !is_space(bb[i]) {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < bb.len() && is_space(bb[j]) {
            j += 1;
        }
        let mut k = j + 1;
        while k < bb.len() && is_word(bb[k]) {
            k += 1;
        }
        if bb.get(j) == Some(&b'@') && k > j + 1 {
            out.push_str(&line[copied..i]);
            copied = k;
            i = k;
        } else {
            i = j;
        }
    }
    out.push_str(&line[copied..]);
    out
}

/// `defaultAliasHeader`.
#[must_use]
pub fn alias_header() -> k9s_render::Header {
    k9s_render::Header(
        ["RESOURCE", "GROUP", "VERSION", "COMMAND"]
            .into_iter()
            .map(k9s_render::HeaderColumn::new)
            .collect(),
    )
}

/// `specialCmd` ; `:ns <nom>` réécrit la ligne en `v1/pods <nom>` et continue (`namespaceCmd`).
fn special(p: &mut Interpreter) -> Result<Option<Action>, String> {
    if p.is_cow_cmd() {
        return Ok(Some(match p.cow_arg() {
            Some(msg) => Action::Cow(msg.to_owned()),
            None => Action::Flash("Invalid command. Use `cow xxx`".to_owned()),
        }));
    }
    if p.is_bail_cmd() {
        return Ok(Some(Action::Quit));
    }
    if p.is_help_cmd() {
        return Ok(Some(Action::Help));
    }
    if p.is_alias_cmd() {
        let filter = p.filter_arg().unwrap_or_default().to_owned();
        return Ok(Some(Action::Aliases { filter }));
    }
    if p.is_xray_cmd() {
        return Ok(Some(Action::Flash(not_ported("xray"))));
    }
    if p.is_rbac_cmd() {
        return Ok(Some(Action::Flash(not_ported("can"))));
    }
    if p.is_context_cmd() {
        // `contextCmd` : avec un nom, `useContext` ; sans nom, la vue des contextes.
        let Some(ct) = p.context_arg() else {
            return Ok(Some(Action::Flash(
                "invalid command use `context xxx`".to_owned(),
            )));
        };
        return Ok(Some(if ct.is_empty() {
            Action::Contexts
        } else {
            Action::UseContext(ct.to_owned())
        }));
    }
    if p.is_namespace_cmd() {
        if let Some(ns) = p.ns_arg().map(str::to_owned) {
            p.reset(known::POD, "");
            p.switch_ns(&ns);
        }
        return Ok(None);
    }
    if p.is_dir_cmd() {
        return Ok(Some(Action::Flash(not_ported("dir"))));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use k9s_cmd::labels::Selector;

    use super::*;
    use crate::meta::Metas;
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::{APIResource, APIResourceList};

    fn commands() -> Commands {
        let res = |name: &str, kind: &str, namespaced: bool, short: &[&str]| APIResource {
            name: name.to_owned(),
            kind: kind.to_owned(),
            namespaced,
            short_names: Some(short.iter().map(|s| (*s).to_owned()).collect()),
            ..APIResource::default()
        };
        let metas = Metas::load(&[
            APIResourceList {
                group_version: "v1".to_owned(),
                resources: vec![
                    res("pods", "Pod", true, &["po"]),
                    res("nodes", "Node", false, &["no"]),
                    res("namespaces", "Namespace", false, &["ns"]),
                ],
            },
            APIResourceList {
                group_version: "apps/v1".to_owned(),
                resources: vec![res("deployments", "Deployment", true, &["deploy"])],
            },
        ]);
        let mut aliases = Aliases::new();
        aliases.load_default_aliases();
        aliases.define("deploy", &["dp"]);
        metas.define_aliases(&mut aliases);
        Commands { aliases, metas }
    }

    fn browse(line: &str, ns: &str) -> Browse {
        match commands().interpret(line, ns) {
            Ok(Action::Browse(b)) => *b,
            other => panic!("{line} : {other:?}"),
        }
    }

    #[test]
    fn ressource_dans_le_namespace_actif() {
        let b = browse("po", "default");
        assert_eq!(b.spec.gvr, Gvr::new(known::POD));
        assert_eq!(b.spec.kind, "Pod");
        assert_eq!(b.spec.ns, "default");
        assert_eq!(b.switch_ns.as_deref(), Some("default"));
        assert_eq!(b.line, "v1/pods default");
        assert_eq!(b.spec.filter, "");
        assert_eq!(b.spec.labels, None);
    }

    #[test]
    fn namespace_en_argument_et_alias_d_alias() {
        let b = browse("dp kube-system", "default");
        assert_eq!(
            b.spec.gvr,
            Gvr::new(known::DP),
            "dp -> deploy -> apps/v1/deployments"
        );
        assert_eq!(b.spec.ns, "kube-system");
        assert_eq!(b.switch_ns.as_deref(), Some("kube-system"));
        let b = browse("pods all", "default");
        assert_eq!(b.spec.ns, "all");
    }

    #[test]
    fn ressource_sans_namespace() {
        let b = browse("no", "default");
        assert_eq!(b.spec.gvr, Gvr::new(known::NODE));
        assert!(!b.spec.namespaced);
        assert_eq!(b.switch_ns, None);
        assert_eq!(b.line, "v1/nodes");
    }

    #[test]
    fn filtres_en_arguments() {
        assert_eq!(browse("po /nginx", "default").spec.filter, "nginx");
        assert_eq!(browse("po -f ngx", "default").spec.filter, "-f ngx");
        let b = browse("po app=web", "default");
        assert_eq!(
            b.spec.labels,
            Some(Selector::parse("app=web").expect("sélecteur"))
        );
        assert_eq!(b.spec.filter, "app=web");
    }

    #[test]
    fn commandes_speciales() {
        let c = commands();
        assert_eq!(c.interpret("q", "default"), Ok(Action::Quit));
        assert_eq!(c.interpret("help", "default"), Ok(Action::Help));
        assert_eq!(
            c.interpret("aliases /pod", "default"),
            Ok(Action::Aliases {
                filter: "pod".to_owned()
            })
        );
        let b = browse("ns kube-system", "default");
        assert_eq!(
            b.spec.gvr,
            Gvr::new(known::POD),
            "`:ns x` montre les pods de x"
        );
        assert_eq!(b.spec.ns, "kube-system");
        assert_eq!(browse("ns", "default").spec.gvr, Gvr::new(known::NS));
    }

    #[test]
    fn erreurs() {
        let c = commands();
        assert_eq!(
            c.interpret("nope", "default"),
            Err("`nope` command not found".to_owned())
        );
        assert!(
            matches!(c.interpret("xray po", "default"), Ok(Action::Flash(e)) if e.contains("not ported")),
            "commande spéciale : un flash (`specialCmd`)"
        );
        assert_eq!(
            c.interpret("cow moo", "default"),
            Ok(Action::Cow("moo".to_owned()))
        );
        assert_eq!(
            c.interpret("cow", "default"),
            Ok(Action::Flash("Invalid command. Use `cow xxx`".to_owned()))
        );
        assert!(
            c.interpret("wk", "default")
                .is_err_and(|e| e.contains("not ported"))
        );
    }

    #[test]
    fn vue_active_sans_contexte() {
        assert_eq!(active_view_line("v1/pods @dev default"), "v1/pods default");
        assert_eq!(active_view_line("po  @a-b_1 @c x"), "po x");
        assert_eq!(active_view_line("po @ x"), "po @ x", "`@` seul : gardé");
        assert_eq!(
            active_view_line("po@dev"),
            "po@dev",
            "pas d'espace avant : gardé"
        );
        assert_eq!(active_view_line("po @gke.x"), "po.x", "comme la regex Go");
    }

    #[test]
    fn contextes() {
        let c = commands();
        assert_eq!(c.interpret("ctx", "default"), Ok(Action::Contexts));
        assert_eq!(c.interpret("contexts", "default"), Ok(Action::Contexts));
        assert_eq!(
            c.interpret("ctx dev", "default"),
            Ok(Action::UseContext("dev".to_owned()))
        );
        let b = browse("po @dev", "default");
        assert_eq!(b.context.as_deref(), Some("dev"));
        assert_eq!(b.ns_arg, None);
        assert_eq!(b.line, "v1/pods @dev default");
        let b = browse("dp kube-system @dev", "default");
        assert_eq!(b.context.as_deref(), Some("dev"));
        assert_eq!(b.ns_arg.as_deref(), Some("kube-system"));
        // `:ns x @ctx` : la ligne est réécrite en `v1/pods x`, le contexte est perdu (comme Go).
        let b = browse("ns kube-system @dev", "default");
        assert_eq!(b.context, None);
        assert_eq!(b.spec.ns, "kube-system");
        assert_eq!(browse("po", "default").context, None);
    }

    #[test]
    fn lignes_des_alias() {
        let c = commands();
        let rows = c.alias_rows();
        let dp = rows
            .iter()
            .find(|r| r.id == known::DP)
            .expect("deployments");
        assert_eq!(dp.fields[0], "deployments");
        assert_eq!(dp.fields[1], "apps");
        assert_eq!(dp.fields[2], "v1");
        assert!(
            dp.fields[3].starts_with("apps/v1/deployments deploy deployment"),
            "{dp:?}"
        );
        assert!(c.completions().contains(&"po".to_owned()));
    }
}
