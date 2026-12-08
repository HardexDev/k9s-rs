//! Texte de la vue YAML : port de `dao.ToYAML` (k9s), c'est-à-dire `printers.YAMLPrinter` et
//! `printers.OmitManagedFieldsPrinter` de cli-runtime, puis `sigs.k8s.io/yaml` (yaml.v2).
//!
//! Vérifié contre les goldens `yaml` (ADR-018).

use serde_json::Value;

/// Erreur de cli-runtime quand l'objet n'a ni `kind` ni `apiVersion` exploitable.
pub const MISSING_GVK_ERR: &str =
    "missing apiVersion or kind; try GetObjectKind().SetGroupVersionKind() if you know the type";

/// Rend `obj` en YAML comme la vue YAML de k9s. Sans `show_managed`, les `metadata.managedFields`
/// sont ôtés : ceux de chaque élément pour une liste (`items` tableau), sinon ceux de l'objet.
///
/// # Errors
/// Le message de Go mot pour mot : type absent ([`MISSING_GVK_ERR`]) ou caractères de contrôle
/// refusés par yaml.v2.
pub fn to_yaml(obj: &Value, show_managed: bool) -> Result<String, String> {
    let mut o = obj.clone();
    if !show_managed {
        omit_managed_fields(&mut o);
    }
    if gvk_empty(&o) {
        return Err(MISSING_GVK_ERR.to_owned());
    }
    k9s_config::yaml::json_to_yaml(&o)
}

/// Remplit `apiVersion` et `kind` s'ils manquent (objets d'une liste kube-rs, ADR-022). Les valeurs
/// présentes ne sont pas touchées ; une valeur vide n'est pas posée.
pub fn fill_type_meta(obj: &mut Value, api_version: &str, kind: &str) {
    let Some(m) = obj.as_object_mut() else {
        return;
    };
    for (k, v) in [("apiVersion", api_version), ("kind", kind)] {
        let missing = m.get(k).and_then(Value::as_str).is_none_or(str::is_empty);
        if missing && !v.is_empty() {
            m.insert(k.to_owned(), Value::String(v.to_owned()));
        }
    }
}

/// `OmitManagedFieldsPrinter` : une liste au sens d'`Unstructured.IsList` a un champ `items`
/// tableau ; on traite ses éléments et on s'arrête au premier qui n'est pas un objet
/// (`EachListItem` rend alors une erreur, ignorée).
fn omit_managed_fields(o: &mut Value) {
    let Some(m) = o.as_object_mut() else {
        return;
    };
    if let Some(Value::Array(items)) = m.get_mut("items") {
        for it in items {
            let Value::Object(child) = it else {
                break;
            };
            remove_managed(child);
        }
        return;
    }
    remove_managed(m);
}

fn remove_managed(m: &mut serde_json::Map<String, Value>) {
    if let Some(Value::Object(meta)) = m.get_mut("metadata") {
        meta.remove("managedFields");
    }
}

/// `GroupVersionKind().Empty()` d'un `Unstructured` : `kind` et `apiVersion` lus comme chaînes,
/// `apiVersion` découpé par `schema.ParseGroupVersion` (vide si invalide).
fn gvk_empty(o: &Value) -> bool {
    let field = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or_default();
    if !field("kind").is_empty() {
        return false;
    }
    let api = field("apiVersion");
    // ParseGroupVersion : "" et "/" sont vides ; plus d'un `/` est une erreur (GVK vide).
    api.is_empty() || api == "/" || api.matches('/').count() > 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn type_meta_rempli_si_absent() {
        let mut o = json!({"metadata": {"name": "x"}, "kind": ""});
        fill_type_meta(&mut o, "apps/v1", "Deployment");
        assert_eq!(o["apiVersion"], "apps/v1");
        assert_eq!(o["kind"], "Deployment");
        let mut o = json!({"apiVersion": "v1", "kind": "Pod"});
        fill_type_meta(&mut o, "apps/v1", "Deployment");
        assert_eq!(o, json!({"apiVersion": "v1", "kind": "Pod"}));
    }

    #[test]
    fn gvk_vide() {
        assert!(gvk_empty(&json!({})));
        assert!(gvk_empty(&json!({"apiVersion": "/"})));
        assert!(gvk_empty(&json!({"apiVersion": "a/b/c"})));
        assert!(gvk_empty(&json!({"apiVersion": 1, "kind": 2})));
        assert!(!gvk_empty(&json!({"apiVersion": "v1"})));
        assert!(!gvk_empty(&json!({"kind": "Pod"})));
    }
}
