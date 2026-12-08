//! Domaine `config-skins` : skin intégré, chargement et inversion des skins.

use k9s_config::color::Color;
use k9s_config::styles::Styles;
use k9s_config::yaml;
use serde_json::json;

use crate::common::{Report, golden, repo_dir, validator};

#[test]
fn stock() {
    let want = golden("config-skins", "stock.json");
    let mut r = Report::default();
    r.check(
        "stock",
        &want["stock"],
        &yaml::canonical(&Styles::new()).unwrap(),
    );
    let mut inv = Styles::new();
    inv.reset(true);
    r.check(
        "stockInvert",
        &want["stockInvert"],
        &yaml::canonical(&inv).unwrap(),
    );
    let mut reset = Styles::new();
    reset.k9s.body.fg_color = Color::new("pink");
    reset.reset(false);
    r.check(
        "resetRestore",
        &want["resetRestore"],
        &yaml::canonical(&reset).unwrap(),
    );
    r.finish("config-skins/stock");
}

#[test]
fn skins() {
    let mut r = Report::default();
    for c in golden("config-skins", "cases.json").as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let bb = match c["file"].as_str() {
            Some(f) => std::fs::read(repo_dir().join(f)).unwrap(),
            None => c["yaml"].as_str().unwrap().as_bytes().to_vec(),
        };
        for (key, invert) in [("plain", false), ("invert", true)] {
            let mut s = Styles::new();
            let err = s.load_bytes(&bb, invert, validator()).is_err();
            let got = json!({
                "error": err,
                "styles": yaml::canonical(&s).unwrap(),
                "menuStyle": s.k9s.frame.menu.fg_style.to_short_string(),
            });
            r.check(&format!("{name} {key}"), &c[key], &got);
        }
    }
    r.finish("config-skins");
}
