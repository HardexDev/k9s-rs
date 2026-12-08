//! ADR-031 : le binaire écrit l'état par contexte d'un bloc, avec une copie `.bak` à la première
//! écriture de la session, et jamais `config.yaml` global. Tout se passe dans un dossier
//! temporaire ; aucun cluster, aucun vrai `~/.config/k9s` ni `~/.local/share/k9s`.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use k9s_config::config::{Config, KubeFlags, Runtime};
use k9s_config::kube::{KubeContext, KubeSettings};
use k9s_config::paths::{Env, Locations};
use k9s_config::schema::Validator;

struct TwoContexts;

impl KubeSettings for TwoContexts {
    fn current_context_name(&self) -> Result<String, String> {
        Ok("ctx".to_owned())
    }

    fn get_context(&self, name: &str) -> Result<KubeContext, String> {
        match name {
            "ctx" => Ok(KubeContext {
                cluster: "cl".to_owned(),
                namespace: "team".to_owned(),
            }),
            "other" => Ok(KubeContext {
                cluster: "cl2".to_owned(),
                namespace: String::new(),
            }),
            _ => Err(format!("no context found for: {name:?}")),
        }
    }
}

fn files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in walkdir::WalkDir::new(dir).min_depth(1) {
        let e = e.unwrap();
        if !e.file_type().is_dir() {
            out.push(e.path().strip_prefix(dir).unwrap().display().to_string());
        }
    }
    out.sort();
    out
}

/// La config comme la monte le binaire : état par contexte écrit, le reste en lecture seule.
fn config(root: &Path) -> (Config, Locations) {
    let r = root.display().to_string();
    let env = Env::new(
        [
            ("HOME", format!("{r}/home")),
            ("XDG_CONFIG_HOME", format!("{r}/config")),
            ("XDG_DATA_HOME", format!("{r}/data")),
            ("XDG_STATE_HOME", format!("{r}/state")),
            ("XDG_CACHE_HOME", format!("{r}/cache")),
        ],
        "tester",
    );
    let loc = Locations::resolve(&env);
    let rt = Runtime {
        locations: Arc::new(loc.clone()),
        env: Arc::new(env),
        validator: Arc::new(Validator::new().expect("schémas")),
        kube: Arc::new(TwoContexts),
        conn: None,
        write: true,
    };
    (Config::new(rt).with_global_writes(false), loc)
}

/// `loadConfiguration` : `Load`, `Refine`, `Save(false)`.
fn boot(c: &mut Config, loc: &Locations) {
    let _ = c.load(&loc.config_file, false);
    c.refine(Some(&mut KubeFlags::default()), None)
        .expect("refine");
    c.save(false).expect("save");
}

const STATE: &str = "data/k9s/clusters/cl/ctx/config.yaml";
const OLD: &str = "k9s:\n  namespace:\n    active: old\n    favorites: [old]\n";

#[test]
fn config_globale_jamais_ecrite_etat_ecrit() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (mut c, loc) = config(tmp.path());
    assert!(!c.global_writes());
    boot(&mut c, &loc);
    c.set_active_namespace("ns1").expect("ns");
    c.set_active_view("dp");
    c.save(true).expect("save");
    assert_eq!(
        files(tmp.path()),
        [STATE],
        "seul l'état du contexte est écrit, pas de .bak pour un fichier neuf"
    );
    assert!(!Path::new(&loc.config_file).exists());
    let state = std::fs::read_to_string(tmp.path().join(STATE)).unwrap();
    assert!(
        state.contains("active: ns1") && state.contains("active: dp"),
        "{state}"
    );
    let mode = std::fs::metadata(tmp.path().join(STATE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn bak_a_la_premiere_ecriture_seulement() {
    let tmp = tempfile::tempdir().expect("tmp");
    let state = tmp.path().join(STATE);
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();
    std::fs::write(&state, OLD).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o640)).unwrap();
    let (mut c, loc) = config(tmp.path());
    boot(&mut c, &loc);
    assert_eq!(
        std::fs::read_to_string(&state).unwrap(),
        OLD,
        "boot : fichier présent, rien d'écrit"
    );
    c.set_active_namespace("ns1").expect("ns");
    c.save(true).expect("save");
    c.set_active_namespace("ns2").expect("ns");
    c.save(true).expect("save");
    let bak = tmp.path().join(format!("{STATE}.bak"));
    assert_eq!(
        std::fs::read_to_string(&bak).unwrap(),
        OLD,
        "le .bak garde l'état d'avant"
    );
    assert!(
        std::fs::read_to_string(&state)
            .unwrap()
            .contains("active: ns2")
    );
    let mode = std::fs::metadata(&state).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640, "droits du fichier existant gardés");
    assert_eq!(
        files(tmp.path()),
        [STATE.to_owned(), format!("{STATE}.bak")],
        "pas de .tmp"
    );

    // Changement de contexte : l'autre contexte a son propre fichier, sans .bak (neuf).
    c.save(true).expect("save");
    c.reset();
    c.activate_context("other").expect("other");
    c.save(true).expect("save");
    assert_eq!(
        files(tmp.path()),
        [
            STATE.to_owned(),
            format!("{STATE}.bak"),
            "data/k9s/clusters/cl2/other/config.yaml".to_owned(),
        ]
    );

    // Une nouvelle session refait le .bak depuis l'état laissé par la précédente.
    let after = std::fs::read_to_string(&state).unwrap();
    let (mut c2, loc2) = config(tmp.path());
    boot(&mut c2, &loc2);
    c2.save(true).expect("save");
    assert_eq!(std::fs::read_to_string(&bak).unwrap(), after);
}

#[test]
fn pas_d_ecriture_sans_bak() {
    let tmp = tempfile::tempdir().expect("tmp");
    let state = tmp.path().join(STATE);
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();
    std::fs::write(&state, OLD).unwrap();
    // Le .bak ne peut pas être créé : c'est un dossier.
    std::fs::create_dir(tmp.path().join(format!("{STATE}.bak"))).unwrap();
    let (mut c, loc) = config(tmp.path());
    boot(&mut c, &loc);
    c.set_active_namespace("ns1").expect("ns");
    assert!(c.save(true).is_err());
    assert_eq!(
        std::fs::read_to_string(&state).unwrap(),
        OLD,
        "fichier intact"
    );
}

#[test]
fn lien_symbolique_suivi() {
    let tmp = tempfile::tempdir().expect("tmp");
    let state = tmp.path().join(STATE);
    std::fs::create_dir_all(state.parent().unwrap()).unwrap();
    let target = tmp.path().join("dotfiles-ctx.yaml");
    std::fs::write(&target, OLD).unwrap();
    std::os::unix::fs::symlink(&target, &state).unwrap();
    let (mut c, loc) = config(tmp.path());
    boot(&mut c, &loc);
    c.set_active_namespace("ns1").expect("ns");
    c.save(true).expect("save");
    assert!(
        std::fs::symlink_metadata(&state)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        std::fs::read_to_string(&target)
            .unwrap()
            .contains("active: ns1")
    );
}

#[test]
fn ecriture_globale_avec_la_variable() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (c, loc) = config(tmp.path());
    let mut c = c.with_global_writes(true);
    boot(&mut c, &loc);
    assert!(
        Path::new(&loc.config_file).exists(),
        "K9S_RS_WRITE_CONFIG=1 : comme Go"
    );
}
