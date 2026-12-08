//! Domaine config-colors.

use k9s_config::color::Color;
use serde_json::{Value, json};

use crate::common::{Report, golden};

#[test]
fn tcell_names_table() {
    let want = golden("config-colors", "tcell-names.json");
    let mut r = Report::default();
    let obj = want.as_object().unwrap();
    for (name, hex) in obj {
        let got = Color::new(name).rgb().map_or(-1, i64::from);
        r.check(name, hex, &json!(got));
    }
    r.finish("config-colors/tcell-names");
}

#[test]
fn colors() {
    let want = golden("config-colors", "colors.json");
    let mut r = Report::default();
    for c in want.as_array().unwrap() {
        let s = c["in"].as_str().unwrap();
        let col = Color::new(s);
        let got: Value = json!({
            "in": s,
            "string": col.to_go_string(),
            "hex": col.rgb().map_or(-1, i64::from),
            "invert": col.invert().0,
        });
        r.check(s, c, &got);
    }
    r.finish("config-colors/colors");
}
