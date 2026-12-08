//! Les sauts : Shift-J vers le propriétaire (`OwnerExtender`, `view/owner_extender.go:40`) et
//! les sauts personnalisés de `jumps.yaml` (`customJump`, `view/custom_jump.go`), lus avant la
//! fonction d'Entrée (`enterCmd`, `view/browser.go:469`).
//!
//! Le navigateur lit l'objet (cache du rendu typé, sinon [`DataSource::get`], retenu au tick
//! s'il tarde) et calcule la cible ; le contrôleur la résout (GVK vers GVR, métadonnées) et
//! empile la vue sans vider la pile.
//!
//! Écarts avec le Go :
//! - les gabarits (`text/template`) ne connaissent que du texte, `.`, les chemins `.a.b` et
//!   `index <chemin> "clé"…` ; le reste est une erreur ;
//! - la vue cible est un navigateur sans les extensions de `customViewers` non portées.
//!
//! [`DataSource::get`]: crate::views::DataSource::get

use std::sync::Arc;

use k9s_cmd::labels::Selector;
use k9s_config::jumps::JumpRule;
use k9s_kube::{CLUSTER_SCOPE, Gvr, is_cluster_scoped, known, namespaced};
use kube::core::DynamicObject;
use serde_json::Value;

use super::Browser;
use crate::app::Cmd;
use crate::flash::FlashLevel;
use crate::view::Effect;
use crate::views::dialog::SelectionDialog;
use crate::views::source::Got;

/// La cible d'un saut personnalisé, que le contrôleur empile (`customJump`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jump {
    /// `targetGVR`.
    pub gvr: Gvr,
    /// Namespace cible (`determineTargetNamespace`) : vide pour tous, `-` hors namespace.
    pub ns: String,
    /// `labelSelector` rendu et lu.
    pub labels: Option<Selector>,
    /// `fieldSelector` rendu.
    pub fields: Option<String>,
}

/// Un propriétaire choisi par Shift-J (`jumpOwner`) : le contrôleur cherche son GVR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerJump {
    /// Namespace de l'objet de départ.
    pub ns: String,
    /// `ownerReference.apiVersion`.
    pub api_version: String,
    /// `ownerReference.kind`.
    pub kind: String,
    /// `ownerReference.name`.
    pub name: String,
    /// Choisi dans la liste « Jump To » : le Go perd alors l'erreur (`findOwnerFor`).
    pub quiet: bool,
}

/// Ce qu'attend une lecture d'objet retenue au tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Need {
    /// Les pods du sélecteur (Entrée sur un workload ou un service).
    ShowPods,
    /// Un saut personnalisé.
    Jump,
    /// Shift-J.
    Owner,
    /// `l` / `p` sur un workload ou un service (précédents si vrai).
    Logs(bool),
}

/// Les ressources dont la vue a Shift-J : la vue par défaut (`command.go:326`) et les vues
/// enregistrées qui passent par `NewOwnerExtender` ; pas les autres vues de `registrar.go`.
#[must_use]
pub(super) fn has_owner_jump(gvr: &Gvr, k9s_meta: bool) -> bool {
    const WITHOUT: [&str; 9] = [
        known::NS,
        known::EV,
        known::NODE,
        known::PC,
        known::HM,
        known::CR,
        known::CRB,
        known::RO,
        known::ROB,
    ];
    !k9s_meta && !WITHOUT.iter().any(|g| gvr.is(g))
}

impl Browser {
    /// L'objet entier de `path` : cache du rendu typé, sinon la source. `Err` vide : réponse
    /// attendue, reprise au tick par [`Need`].
    pub(super) fn object(&mut self, need: Need, path: &str) -> Result<Arc<DynamicObject>, String> {
        if let Some(o) = self.cached(path) {
            return Ok(o);
        }
        match self.env.source.get(&self.spec.gvr, path) {
            Got::Ready(o) => Ok(o),
            Got::Pending => {
                self.pending_enter = Some((need, path.to_owned()));
                Err(String::new())
            }
            Got::Failed(e) => Err(e),
        }
    }

    /// La règle de saut de la ressource (`CustomJumps().GetRule`).
    pub(super) fn jump_rule(&self) -> Option<JumpRule> {
        self.jumps.get_rule(&self.spec.gvr.to_string()).cloned()
    }

    /// `customJump` ; l'erreur part en flash `Custom jump failed: …`.
    pub(super) fn custom_jump(&mut self, rule: &JumpRule, path: &str) -> Vec<Effect> {
        let o = match self.object(Need::Jump, path) {
            Ok(o) => o,
            Err(e) if e.is_empty() => return Vec::new(),
            Err(e) => return jump_failed(&format!("failed to fetch source resource: {e}")),
        };
        match jump_target(rule, path, &o) {
            Ok(j) => vec![Effect::Cmd(Cmd::Jump(Box::new(j)))],
            Err(e) => jump_failed(&e),
        }
    }

    /// `ownerCmd` + `findOwnerFor` : un propriétaire, on y va ; plusieurs, la liste
    /// « Jump To » ; aucun, un avertissement.
    pub(super) fn jump_owner(&mut self, path: &str) -> Vec<Effect> {
        let warn = |e: &str| {
            vec![Effect::Flash(
                FlashLevel::Warn,
                format!("Unable to jump owner: {e}"),
            )]
        };
        let o = match self.object(Need::Owner, path) {
            Ok(o) => o,
            Err(e) if e.is_empty() => return Vec::new(),
            Err(e) => return warn(&e),
        };
        let ns = namespaced(path).0.to_owned();
        let refs = o.metadata.owner_references.clone().unwrap_or_default();
        let jump = |r: &k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference,
                    quiet: bool| {
            Effect::Cmd(Cmd::JumpOwner(Box::new(OwnerJump {
                ns: ns.clone(),
                api_version: r.api_version.clone(),
                kind: r.kind.clone(),
                name: r.name.clone(),
                quiet,
            })))
        };
        match refs.as_slice() {
            [] => warn("no owner found"),
            [r] => vec![jump(r, false)],
            rr => {
                let options = rr
                    .iter()
                    .enumerate()
                    .map(|(i, r)| (format!("{i}: {}", r.kind), vec![jump(r, true)]))
                    .collect();
                vec![Effect::Dialog(Box::new(SelectionDialog::new(
                    "Jump To", options,
                )))]
            }
        }
    }
}

fn jump_failed(e: &str) -> Vec<Effect> {
    vec![Effect::Flash(
        FlashLevel::Err,
        format!("Custom jump failed: {e}"),
    )]
}

/// La cible d'une règle pour l'objet `o` de `path`.
fn jump_target(rule: &JumpRule, path: &str, o: &DynamicObject) -> Result<Jump, String> {
    let data = serde_json::to_value(o).map_err(|e| e.to_string())?;
    let ns = target_namespace(path, &rule.target_namespace, &data)?;
    let labels = if rule.label_selector.is_empty() {
        None
    } else {
        let text = apply_template(&rule.label_selector, &data)
            .map_err(|e| format!("failed to process label selector template: {e}"))?;
        Some(Selector::parse(&text).map_err(|e| format!("invalid label selector: {e}"))?)
    };
    let fields = if rule.field_selector.is_empty() {
        None
    } else {
        Some(
            apply_template(&rule.field_selector, &data)
                .map_err(|e| format!("failed to process field selector template: {e}"))?,
        )
    };
    Ok(Jump {
        gvr: Gvr::new(&rule.target_gvr),
        ns,
        labels,
        fields,
    })
}

/// `determineTargetNamespace` : vide, celui de l'objet (`-` hors namespace) ; `all`, tous ;
/// un gabarit s'il contient `{{` ; sinon tel quel.
///
/// # Errors
/// Gabarit en erreur.
pub fn target_namespace(path: &str, config: &str, data: &Value) -> Result<String, String> {
    let (ns, _) = namespaced(path);
    Ok(match config {
        "" if is_cluster_scoped(ns) => CLUSTER_SCOPE.to_owned(),
        "" => ns.to_owned(),
        "all" => String::new(),
        t if t.contains("{{") => apply_template(t, data)?,
        t => t.to_owned(),
    })
}

/// `applyTemplate` : `text/template` sur l'objet, réduit au texte, à `.`, aux chemins `.a.b`
/// et à `index <chemin> "clé"…`. Une clé absente donne `<no value>`, comme en Go.
///
/// # Errors
/// Action non fermée ou non prise en charge, chemin à travers une valeur absente.
pub fn apply_template(tmpl: &str, data: &Value) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = tmpl;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after
            .find("}}")
            .ok_or_else(|| "template: selector:1: unclosed action".to_owned())?;
        let mut action = &after[..end];
        if let Some(a) = action.strip_prefix("- ") {
            out.truncate(out.trim_end().len());
            action = a;
        }
        rest = &after[end + 2..];
        if let Some(a) = action.strip_suffix(" -") {
            rest = rest.trim_start();
            action = a;
        }
        out.push_str(&go_print(eval(action.trim(), data)?));
    }
    out.push_str(rest);
    Ok(out)
}

/// La valeur d'une action ; `None` : absente.
fn eval<'a>(action: &str, data: &'a Value) -> Result<Option<&'a Value>, String> {
    let words = split_words(action)?;
    match words.as_slice() {
        [w] if w.starts_with('.') => field(w, data),
        [f, w, keys @ ..] if f == "index" && w.starts_with('.') => {
            let mut v = field(w, data)?;
            for k in keys {
                let k = k
                    .strip_prefix('"')
                    .and_then(|k| k.strip_suffix('"'))
                    .ok_or_else(|| format!("template: selector: unsupported index key {k}"))?;
                v = match v {
                    Some(Value::Object(m)) => m.get(k),
                    None | Some(Value::Null) => None,
                    Some(_) => {
                        return Err(format!(
                            "template: selector: error calling index: cannot index with {k:?}"
                        ));
                    }
                };
            }
            Ok(v)
        }
        _ => Err(format!(
            "template: selector: unsupported action {{{{{action}}}}}"
        )),
    }
}

/// `.a.b.c` sur l'objet ; `.` : l'objet.
fn field<'a>(path: &str, data: &'a Value) -> Result<Option<&'a Value>, String> {
    let mut v = Some(data);
    for name in path.split('.').skip(1).filter(|s| !s.is_empty()) {
        v = match v {
            Some(Value::Object(m)) => m.get(name),
            _ => {
                return Err(format!(
                    "template: selector: executing \"selector\" at <{path}>: nil pointer evaluating interface {{}}.{name}"
                ));
            }
        };
    }
    Ok(v)
}

/// Mots d'une action : chaînes entre guillemets gardées entières.
fn split_words(action: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cc = action.chars().peekable();
    while let Some(&c) = cc.peek() {
        if c.is_whitespace() {
            cc.next();
        } else if c == '"' {
            let mut w = String::from(cc.next().unwrap_or('"'));
            loop {
                match cc.next() {
                    Some('"') => break,
                    Some(c) => w.push(c),
                    None => return Err("template: selector:1: unterminated quoted string".into()),
                }
            }
            w.push('"');
            out.push(w);
        } else {
            let mut w = String::new();
            while let Some(&c) = cc.peek().filter(|c| !c.is_whitespace()) {
                w.push(c);
                cc.next();
            }
            out.push(w);
        }
    }
    Ok(out)
}

/// `fmt.Print` d'une valeur de `map[string]any` : `map[a:1 b:x]`, `[a b]`, `<nil>`.
fn go_print(v: Option<&Value>) -> String {
    match v {
        None => "<no value>".to_owned(),
        Some(v) => go_value(v),
    }
}

fn go_value(v: &Value) -> String {
    match v {
        Value::Null => "<nil>".to_owned(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(a) => format!("[{}]", a.iter().map(go_value).collect::<Vec<_>>().join(" ")),
        Value::Object(m) => {
            let mut kv: Vec<_> = m.iter().collect();
            kv.sort_by_key(|(k, _)| *k);
            let kv: Vec<_> = kv
                .into_iter()
                .map(|(k, v)| format!("{k}:{}", go_value(v)))
                .collect();
            format!("map[{}]", kv.join(" "))
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn gabarits() {
        let d = json!({
            "metadata": {"name": "web", "labels": {"app.kubernetes.io/name": "front", "n": 3}},
            "spec": {"ports": [80, 443], "sel": {"b": "y", "a": "x"}},
        });
        let t = |s: &str| apply_template(s, &d);
        assert_eq!(t("app={{.metadata.name}}"), Ok("app=web".into()));
        assert_eq!(t("a={{ .metadata.name }},b=c"), Ok("a=web,b=c".into()));
        assert_eq!(
            t(r#"{{index .metadata.labels "app.kubernetes.io/name"}}"#),
            Ok("front".into())
        );
        assert_eq!(t("{{.metadata.labels.n}}"), Ok("3".into()));
        assert_eq!(t("{{.metadata.nope}}"), Ok("<no value>".into()));
        assert_eq!(
            t(r#"{{index .metadata.labels "x"}}"#),
            Ok("<no value>".into())
        );
        assert_eq!(
            t("{{.spec.ports}} {{.spec.sel}}"),
            Ok("[80 443] map[a:x b:y]".into())
        );
        assert_eq!(t("a {{- .metadata.name -}} b"), Ok("awebb".into()));
        assert!(t("{{.metadata.nope.x}}").is_err(), "nil pointer");
        assert!(t("{{.metadata.name").is_err(), "non fermé");
        assert!(t("{{printf \"%s\" .x}}").is_err(), "non pris en charge");
    }

    #[test]
    fn namespace_cible() {
        let d = json!({"metadata": {"name": "web"}});
        assert_eq!(target_namespace("team/web", "", &d), Ok("team".into()));
        assert_eq!(target_namespace("-/n1", "", &d), Ok("-".into()));
        assert_eq!(target_namespace("team/web", "all", &d), Ok(String::new()));
        assert_eq!(target_namespace("team/web", "prod", &d), Ok("prod".into()));
        assert_eq!(
            target_namespace("team/web", "{{.metadata.name}}-ns", &d),
            Ok("web-ns".into())
        );
    }
}
