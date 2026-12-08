//! ADR-025 : sans `K9S_RS_WRITE_CONFIG=1`, la config k9s est lue mais rien n'est écrit. Tout se
//! passe dans un dossier temporaire ; aucun cluster, aucun vrai `~/.config/k9s`.

use std::sync::Arc;

use k9s_config::config::{Config, KubeFlags, Runtime};
use k9s_config::k9s::Flags;
use k9s_config::kube::{KubeContext, KubeSettings};
use k9s_config::paths::{Env, Locations};
use k9s_config::schema::Validator;

struct OneContext;

impl KubeSettings for OneContext {
    fn current_context_name(&self) -> Result<String, String> {
        Ok("ctx".to_owned())
    }

    fn get_context(&self, name: &str) -> Result<KubeContext, String> {
        if name != "ctx" {
            return Err(format!("no context found for: {name:?}"));
        }
        Ok(KubeContext {
            cluster: "cl".to_owned(),
            namespace: "team".to_owned(),
        })
    }
}

fn files(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).expect("dossier").flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files(&p));
        } else {
            out.push(p.display().to_string());
        }
    }
    out
}

fn config(root: &std::path::Path, write: bool) -> (Config, Locations) {
    let r = root.display().to_string();
    let env = Env::new(
        [
            ("HOME", r.clone()),
            ("K9S_CONFIG_DIR", format!("{r}/k9s")),
            ("XDG_CONFIG_HOME", format!("{r}/xdg/config")),
            ("XDG_DATA_HOME", format!("{r}/xdg/data")),
            ("XDG_STATE_HOME", format!("{r}/xdg/state")),
            ("XDG_CACHE_HOME", format!("{r}/xdg/cache")),
        ],
        "tester",
    );
    let loc = Locations::resolve(&env);
    let rt = Runtime {
        locations: Arc::new(loc.clone()),
        env: Arc::new(env),
        validator: Arc::new(Validator::new().expect("schémas")),
        kube: Arc::new(OneContext),
        conn: None,
        write,
    };
    (Config::new(rt), loc)
}

/// L'ordre de `loadConfiguration` : `Load` (erreur seulement journalisée), `Override`, `Refine`,
/// puis `Save(false)`, et un Ctrl-P (`Save(true)`) plus tard.
fn boot(c: &mut Config, loc: &Locations) -> bool {
    let path = loc.config_file.clone();
    let loaded = c.load(&path, false).is_ok();
    let flags = Flags::new(&loc.log_file, "");
    c.k9s.override_with(&flags);
    c.refine(Some(&mut KubeFlags::default()), Some(&flags))
        .expect("refine");
    c.save(false).expect("save");
    c.set_active_view("dp");
    c.save(true).expect("save");
    loaded
}

#[test]
fn rien_n_est_ecrit_en_lecture_seule() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (mut c, loc) = config(tmp.path(), false);
    assert!(
        boot(&mut c, &loc),
        "config absente : valeurs par défaut, sans erreur"
    );
    assert_eq!(
        c.active_namespace(),
        "team",
        "la config du contexte vit en mémoire"
    );
    assert_eq!(c.active_view(), "dp");
    assert!(files(tmp.path()).is_empty(), "{:?}", files(tmp.path()));
}

#[test]
fn ecriture_permise_avec_la_variable() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (mut c, loc) = config(tmp.path(), true);
    boot(&mut c, &loc);
    let ff = files(tmp.path());
    assert!(ff.contains(&loc.config_file), "{ff:?}");
    assert!(
        ff.iter()
            .any(|f| f.ends_with("clusters/cl/ctx/config.yaml")),
        "{ff:?}"
    );
}
