//! Goldens `render-*` produits par l'oracle Go (ADR-018) :
//! `go run ./rust/oracle -out rust/goldens render-helpers render-model render-pod render-dp render-table
//! render-container render-svc render-ns render-sec render-cm render-sa render-pv render-pvc render-ep
//! render-eps`.
//!
//! Les dates du corpus sont relatives (`$NOW-3h25m`) : l'oracle les résout juste avant de rendre
//! avec la vraie horloge, ce test avec une horloge fixe ([`NOW`]). Les âges affichés ne dépendent
//! donc pas du moment de la génération.
//!
//! Tous les messages d'erreur sont comparés mot pour mot (sélecteurs de labels, quantités), sauf
//! ceux de `FromUnstructured` (renderers natifs) : seule leur présence l'est (ADR-018).

use std::collections::BTreeMap;
use std::path::PathBuf;

use jiff::{SignedDuration, Timestamp};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use k9s_config::views::ViewSetting;
use k9s_kube::{ColumnDefinition, Gvr, RowObject, Table, TableRow};
use k9s_render::{
    Align, Attrs, ContainerRenderer, DeltaRow, DeploymentRenderer, FilterOpts, Header,
    HeaderColumn, NativeRenderer, PodContainers, PodMetrics, PodRenderer, PodWithMetrics, Quantity,
    Renderer, ResEvent, Row, RowEvent, RowEvents, RowStyle, SortColumn, TableData, TableRenderer,
    default_colorer, extract_label_selector, fuzzy_find, human_duration, is_fuzzy_selector,
    is_inverse_selector, is_label_selector, less, to_age, to_age_human,
};
use kube::core::DynamicObject;
use serde_json::{Value, json};

/// L'horloge fixe du test.
const NOW: &str = "2026-06-15T12:00:00Z";

fn now() -> Timestamp {
    NOW.parse().expect("NOW")
}

fn golden(domain: &str, file: &str) -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../goldens")
        .join(domain)
        .join(file);
    let raw = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn s(v: &Value) -> &str {
    v.as_str().expect("chaîne attendue")
}

fn arr(v: &Value) -> &Vec<Value> {
    v.as_array().expect("tableau attendu")
}

fn strings(v: &Value) -> Vec<String> {
    arr(v).iter().map(|x| s(x).to_owned()).collect()
}

/// Compte les écarts au lieu de s'arrêter au premier, pour voir l'ampleur d'un problème.
#[derive(Default)]
struct Report {
    errors: Vec<String>,
    total: usize,
}

impl Report {
    fn check(&mut self, what: impl std::fmt::Display, got: &Value, want: &Value) {
        self.total += 1;
        if got != want {
            self.errors
                .push(format!("{what}\n  obtenu : {got}\n  attendu: {want}"));
        }
    }

    fn finish(self) {
        assert!(self.total > 0, "aucun cas comparé");
        assert!(
            self.errors.is_empty(),
            "{}/{} écarts :\n{}",
            self.errors.len(),
            self.total,
            self.errors.join("\n")
        );
    }
}

// ----------------------------------------------------------------------------
// Dates relatives

/// `time.ParseDuration` pour les formes du corpus : `[-+]` puis des `<nombre><unité>`.
fn parse_go_duration(s: &str) -> SignedDuration {
    let (neg, mut rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let mut nanos: i128 = 0;
    while !rest.is_empty() {
        let n = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .expect("unité");
        let (num, tail) = rest.split_at(n);
        let u = tail
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(tail.len());
        let (unit, tail) = tail.split_at(u);
        let scale: i128 = match unit {
            "ns" => 1,
            "us" | "µs" => 1_000,
            "ms" => 1_000_000,
            "s" => 1_000_000_000,
            "m" => 60_000_000_000,
            "h" => 3_600_000_000_000,
            _ => panic!("unité {unit:?} dans {s:?}"),
        };
        let (int, frac) = num.split_once('.').unwrap_or((num, ""));
        nanos += int.parse::<i128>().unwrap_or(0) * scale;
        if !frac.is_empty() {
            let f: i128 = frac.parse().expect("fraction");
            nanos += f * scale / 10i128.pow(u32::try_from(frac.len()).expect("len"));
        }
        rest = tail;
    }
    let nanos = if neg { -nanos } else { nanos };
    SignedDuration::from_nanos(i64::try_from(nanos).expect("durée"))
}

/// Résout `$NOW[±durée]` en date RFC3339 relative à [`NOW`].
fn resolve_str(s: &str) -> String {
    match s.strip_prefix("$NOW") {
        None => s.to_owned(),
        Some("") => now().to_string(),
        Some(d) => now()
            .checked_add(parse_go_duration(d))
            .expect("date")
            .to_string(),
    }
}

fn resolve(v: &Value) -> Value {
    match v {
        Value::String(x) => Value::String(resolve_str(x)),
        Value::Array(a) => Value::Array(a.iter().map(resolve).collect()),
        Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), resolve(v))).collect()),
        _ => v.clone(),
    }
}

// ----------------------------------------------------------------------------
// Conversions vers le JSON des goldens

fn align_num(a: Align) -> i64 {
    match a {
        Align::Left => 0,
        Align::Center => 1,
        Align::Right => 2,
    }
}

fn header_json(h: &Header) -> Value {
    Value::Array(
        h.columns()
            .iter()
            .map(|c| {
                let a = &c.attrs;
                json!({
                    "name": c.name, "align": align_num(a.align), "wide": a.wide, "show": a.show,
                    "mx": a.mx, "mxc": a.mxc, "mxm": a.mxm, "time": a.time,
                    "capacity": a.capacity, "vs": a.vs, "hide": a.hide,
                })
            })
            .collect(),
    )
}

fn header_of(v: &Value) -> Header {
    let b = |c: &Value, k: &str| c[k].as_bool().unwrap_or(false);
    Header(
        arr(v)
            .iter()
            .map(|c| {
                let align = match c["align"].as_i64().unwrap_or(0) {
                    1 => Align::Center,
                    2 => Align::Right,
                    _ => Align::Left,
                };
                HeaderColumn::with(
                    s(&c["name"]),
                    Attrs {
                        align,
                        wide: b(c, "wide"),
                        show: b(c, "show"),
                        mx: b(c, "mx"),
                        mxc: b(c, "mxc"),
                        mxm: b(c, "mxm"),
                        time: b(c, "time"),
                        capacity: b(c, "capacity"),
                        vs: b(c, "vs"),
                        hide: b(c, "hide"),
                    },
                )
            })
            .collect(),
    )
}

const KINDS: [(&str, ResEvent); 4] = [
    ("add", ResEvent::Add),
    ("update", ResEvent::Update),
    ("unchanged", ResEvent::Unchanged),
    ("delete", ResEvent::Delete),
];

fn kind_name(k: ResEvent) -> &'static str {
    KINDS.iter().find(|(_, e)| *e == k).map_or("?", |(n, _)| n)
}

fn row_json(r: &Row) -> Value {
    json!({ "id": r.id, "fields": r.fields, "hasAge": r.age.is_some() })
}

/// Le style de `row` pour chaque genre d'événement.
fn colors_json(color: impl Fn(&RowEvent) -> String, row: &Row) -> Value {
    let m: BTreeMap<&str, String> = KINDS
        .iter()
        .map(|(n, k)| (*n, color(&RowEvent::new(*k, row.clone()))))
        .collect();
    json!(m)
}

/// Une ligne rendue au format `renderedRow` de l'oracle.
fn rendered(name: &str, res: Result<Row, String>, color: impl Fn(&RowEvent) -> String) -> Value {
    match res {
        Ok(row) => json!({
            "name": name, "row": row_json(&row), "colors": colors_json(color, &row), "error": "",
        }),
        Err(e) => json!({ "name": name, "row": null, "colors": null, "error": e }),
    }
}

fn events_json(rr: &RowEvents) -> Value {
    Value::Array(
        rr.iter()
            .map(|e| {
                json!({
                    "kind": kind_name(e.kind), "id": e.row.id, "fields": e.row.fields,
                    "deltas": e.deltas.0,
                })
            })
            .collect(),
    )
}

fn ids(td: &TableData) -> Value {
    json!(td.rows().map(|e| e.row.id.clone()).collect::<Vec<_>>())
}

// ----------------------------------------------------------------------------
// render-helpers

#[test]
fn helpers_durations() {
    let mut r = Report::default();
    for c in arr(&golden("render-helpers", "durations.json")) {
        let d = SignedDuration::from_nanos(c["nanos"].as_i64().expect("nanos"));
        r.check(s(&c["in"]), &json!(human_duration(d)), &c["human"]);
    }
    r.finish();
}

#[test]
fn helpers_ages() {
    let mut r = Report::default();
    for c in arr(&golden("render-helpers", "ages.json")) {
        let input = resolve_str(s(&c["in"]));
        r.check(
            format!("decorator {:?}", s(&c["in"])),
            &json!(to_age_human(&input, now())),
            &c["decorator"],
        );
        let stamp = if input.is_empty() {
            Some(None)
        } else {
            input.parse::<Timestamp>().ok().map(Some)
        };
        // ToAge n'a de sens que sur une date valide ; le golden le dit par isStamp.
        r.check(
            format!("isStamp {:?}", s(&c["in"])),
            &json!(stamp.is_some()),
            &c["isStamp"],
        );
        if let Some(t) = stamp {
            r.check(
                format!("toAge {:?}", s(&c["in"])),
                &json!(to_age(t, now())),
                &c["toAge"],
            );
        }
    }
    r.finish();
}

#[test]
fn helpers_quantities() {
    let mut r = Report::default();
    for c in arr(&golden("render-helpers", "quantities.json")) {
        let got = match Quantity::parse(s(&c["in"])) {
            Ok(q) => {
                json!({ "in": c["in"], "ok": true, "milli": q.milli_value(), "value": q.value() })
            }
            Err(_) => json!({ "in": c["in"], "ok": false, "milli": 0, "value": 0 }),
        };
        r.check(format!("{:?}", s(&c["in"])), &got, c);
    }
    r.finish();
}

#[test]
fn helpers_fuzzy() {
    let g = golden("render-helpers", "fuzzy.json");
    let data = strings(&g["data"]);
    let mut r = Report::default();
    for c in arr(&g["cases"]) {
        let got: Vec<Value> = fuzzy_find(s(&c["pattern"]), &data)
            .into_iter()
            .map(|m| {
                json!({ "str": m.str, "index": m.index, "indexes": m.matched_indexes, "score": m.score })
            })
            .collect();
        r.check(
            format!("{:?}", s(&c["pattern"])),
            &json!(got),
            &c["matches"],
        );
    }
    r.finish();
}

#[test]
fn helpers_less() {
    let g = golden("render-helpers", "less.json");
    let values = strings(&g["values"]);
    let modes = [
        ("natural", (false, false, false)),
        ("number", (true, false, false)),
        ("duration", (false, true, false)),
        ("capacity", (false, false, true)),
    ];
    let mut r = Report::default();
    for (name, (num, dur, cap)) in modes {
        let want = arr(&g["matrix"][name]);
        for (i, a) in values.iter().enumerate() {
            let row: String = values
                .iter()
                .enumerate()
                .map(|(j, b)| {
                    let l = less(num, dur, cap, &format!("id{i}"), &format!("id{j}"), a, b);
                    if l { '1' } else { '0' }
                })
                .collect();
            r.check(format!("{name} {a:?}"), &json!(row), &want[i]);
        }
    }
    r.finish();
}

#[test]
fn helpers_selectors() {
    let mut r = Report::default();
    for c in arr(&golden("render-helpers", "selectors.json")) {
        let input = s(&c["in"]);
        let fuzzy = is_fuzzy_selector(input);
        let selector = match extract_label_selector(input) {
            Ok(sel) => json!({ "selector": sel.to_string(), "error": "" }),
            Err(e) => json!({ "selector": "", "error": e.to_string() }),
        };
        let got = json!({
            "in": input,
            "isLabel": is_label_selector(input),
            "fuzzy": { "v": fuzzy.unwrap_or(""), "ok": fuzzy.is_some() },
            "inverse": is_inverse_selector(input),
            "selector": selector,
        });
        r.check(format!("{input:?}"), &got, c);
    }
    r.finish();
}

// ----------------------------------------------------------------------------
// render-model

/// Les en-têtes nommés du golden : ceux des renderers Rust pour `pod` et `dp`, les autres lus.
fn model_headers() -> BTreeMap<String, Header> {
    let g = golden("render-model", "headers.json");
    g["headers"]
        .as_object()
        .expect("objet")
        .iter()
        .map(|(n, h)| {
            let header = match n.as_str() {
                "pod" => PodRenderer::default().header(""),
                "dp" => DeploymentRenderer.header(""),
                _ => header_of(&h["header"]),
            };
            (n.clone(), header)
        })
        .collect()
}

#[test]
fn model_headers_ops() {
    let g = golden("render-model", "headers.json");
    let ops = &g["ops"];
    let mut r = Report::default();
    for (n, h) in model_headers() {
        let want = &g["headers"][&n];
        r.check(format!("{n} header"), &header_json(&h), &want["header"]);
        r.check(
            format!("{n} columnNames"),
            &json!({ "false": h.column_names(false), "true": h.column_names(true) }),
            &want["columnNames"],
        );
        r.check(format!("{n} hasAge"), &json!(h.has_age()), &want["hasAge"]);
        let index_of: Vec<Value> = arr(&ops["indexOf"])
            .iter()
            .map(|c| {
                let one = |wide| match h.index_of(s(c), wide) {
                    Some(i) => json!([i, true]),
                    None => json!([-1, false]),
                };
                json!([one(false), one(true)])
            })
            .collect();
        r.check(format!("{n} indexOf"), &json!(index_of), &want["indexOf"]);
        let filter_cols: Vec<Value> = arr(&ops["namespaces"])
            .iter()
            .map(|ns| {
                json!([
                    h.filter_col_indices(s(ns), false),
                    h.filter_col_indices(s(ns), true)
                ])
            })
            .collect();
        r.check(
            format!("{n} filterCols"),
            &json!(filter_cols),
            &want["filterCols"],
        );
        // IsTimeCol de -1 à len inclus.
        let mut time_cols = vec![false];
        time_cols.extend((0..=h.len()).map(|i| h.is_time_col(i)));
        r.check(
            format!("{n} timeCols"),
            &json!(time_cols),
            &want["timeCols"],
        );
    }
    r.finish();
}

#[test]
fn model_deltas() {
    let g = golden("render-model", "deltas.json");
    let headers = model_headers();
    let h = &headers[s(&g["in"]["header"])];
    let mut r = Report::default();
    for (i, p) in arr(&g["in"]["pairs"]).iter().enumerate() {
        let o = Row::new("", strings(&p[0]));
        let n = Row::new("", strings(&p[1]));
        let d = DeltaRow::new(&o, &n, h);
        r.check(
            format!("pair {i}"),
            &json!({ "delta": d.0, "isBlank": d.is_blank() }),
            &g["deltas"][i],
        );
    }
    r.finish();
}

#[test]
fn model_colorer() {
    let g = golden("render-model", "colorer.json");
    let headers = model_headers();
    let mut r = Report::default();
    for (i, c) in arr(&g["in"]).iter().enumerate() {
        let h = &headers[s(&c["header"])];
        let ns = s(&c["ns"]);
        let row = Row::new("", strings(&c["fields"]));
        let got = colors_json(|re| format!("{:?}", default_colorer(ns, h, re)), &row);
        r.check(format!("colorer {i}"), &got, &g["colors"][i]);
    }
    r.finish();
}

#[test]
fn model_table_data() {
    let headers = model_headers();
    let mut r = Report::default();
    for sc in arr(&golden("render-model", "tables.json")) {
        let name = s(&sc["name"]);
        let input = &sc["in"];
        let ns = s(&input["ns"]);
        let mut td = TableData::with(
            Gvr::new("v1/pods"),
            ns,
            headers[s(&input["header"])].clone(),
            RowEvents::new(),
        );
        for (i, up) in arr(&input["updates"]).iter().enumerate() {
            let rows = arr(up)
                .iter()
                .map(|x| Row {
                    id: s(&x["id"]).to_owned(),
                    fields: strings(&x["fields"]),
                    age: x["age"]
                        .as_str()
                        .filter(|a| !a.is_empty())
                        .map(|a| resolve_str(a).parse().expect("date")),
                })
                .collect();
            td.update(rows);
            r.check(
                format!("{name} step {i}"),
                &events_json(td.row_events()),
                &sc["steps"][i],
            );
        }
        for (i, f) in arr(&input["filters"]).iter().enumerate() {
            let opts = FilterOpts {
                filter: s(&f["filter"]).to_owned(),
                toast: f["toast"].as_bool().unwrap_or(false),
                invert: false,
            };
            r.check(
                format!("{name} filter {f}"),
                &ids(&td.filter(&opts)),
                &sc["filters"][i],
            );
        }
        for (i, so) in arr(&input["sorts"]).iter().enumerate() {
            let mut c = td.clone();
            c.sort(&SortColumn::new(
                s(&so["name"]),
                so["asc"].as_bool().expect("asc"),
            ));
            r.check(format!("{name} sort {so}"), &ids(&c), &sc["sorts"][i]);
        }
        for (i, c) in arr(&input["sortCols"]).iter().enumerate() {
            let vs = (!c["vs"].is_null()).then(|| ViewSetting {
                columns: strings(&c["vs"]["columns"]),
                sort_column: s(&c["vs"]["sortColumn"]).to_owned(),
            });
            let cur = SortColumn::new(s(&c["sc"]["name"]), c["sc"]["asc"].as_bool().expect("asc"));
            let got =
                td.compute_sort_col(vs.as_ref(), &cur, c["manual"].as_bool().expect("manual"));
            r.check(
                format!("{name} sortCol {c}"),
                &json!({ "name": got.name, "asc": got.asc }),
                &sc["sortCols"][i],
            );
        }
    }
    r.finish();
}

// ----------------------------------------------------------------------------
// render-pod, render-dp

fn dynamic(v: &Value) -> DynamicObject {
    serde_json::from_value(resolve(v)).expect("objet k8s")
}

#[test]
fn pods() {
    let g = golden("render-pod", "rows.json");
    let p = PodRenderer::default();
    let mut r = Report::default();
    let h = p.header("");
    r.check("header", &header_json(&h), &g["header"]);
    for (i, c) in arr(&g["in"]).iter().enumerate() {
        let name = s(&c["name"]);
        let ns = s(&c["ns"]);
        let obj = dynamic(&c["object"]);
        let mx: Option<PodMetrics> = c
            .get("metrics")
            .map(|m| serde_json::from_value(resolve(m)).expect("métriques"));
        let res = p
            .render(
                PodWithMetrics {
                    raw: &obj,
                    mx: mx.as_ref(),
                },
                ns,
                now(),
            )
            .map_err(|e| e.to_string());
        let got = rendered(name, res, |re| format!("{:?}", p.color(ns, &h, re)));
        r.check(name, &got, &g["rows"][i]);
    }
    r.finish();
}

#[test]
fn deployments() {
    let g = golden("render-dp", "rows.json");
    let d = DeploymentRenderer;
    let mut r = Report::default();
    let h = d.header("");
    r.check("header", &header_json(&h), &g["header"]);
    for (i, c) in arr(&g["in"]).iter().enumerate() {
        let name = s(&c["name"]);
        let ns = s(&c["ns"]);
        let obj = dynamic(&c["object"]);
        let res = d.render(&obj, ns, now()).map_err(|e| e.to_string());
        let got = rendered(name, res, |re| format!("{:?}", d.color(ns, &h, re)));
        r.check(name, &got, &g["rows"][i]);
    }
    r.finish();
}

/// `render-container` : liste des conteneurs (`dao.Container.List`) puis rendu de chacun.
///
/// Exception à la comparaison mot pour mot (ADR-018) : une quantité invalide fait échouer le pod
/// au décodage en Go (`FromUnstructured`), au rendu du conteneur ici ; seule la présence de
/// l'erreur est comparée.
#[test]
fn containers() {
    let g = golden("render-container", "rows.json");
    let r = ContainerRenderer::default();
    let h = r.header("");
    let mut rep = Report::default();
    rep.check("header", &header_json(&h), &g["header"]);
    for (i, c) in arr(&g["in"]).iter().enumerate() {
        let name = s(&c["name"]);
        let ns = s(&c["ns"]);
        let want = &g["pods"][i];
        let obj = dynamic(&c["object"]);
        let mx: Option<PodMetrics> = c
            .get("metrics")
            .map(|m| serde_json::from_value(resolve(m)).expect("métriques"));
        let got = PodContainers::from_pod(&obj)
            .map_err(|e| e.to_string())
            .and_then(|pc| {
                pc.rows(mx.as_ref())
                    .into_iter()
                    .map(|cr| {
                        let row = r.render(cr, ns, now()).map_err(|e| e.to_string())?;
                        Ok(rendered(cr.idx, Ok(row), |re| {
                            format!("{:?}", r.color(ns, &h, re))
                        }))
                    })
                    .collect::<Result<Vec<_>, String>>()
            });
        match got {
            Ok(rows) => rep.check(
                name,
                &json!({ "name": name, "rows": rows, "error": "" }),
                want,
            ),
            Err(e) => rep.check(
                format!("{name} : erreur {e:?}"),
                &json!(true),
                &json!(!s(&want["error"]).is_empty()),
            ),
        }
    }
    rep.finish();
}

/// Les pods passent aussi par [`TableData::render`] : tout est ajouté, dans l'ordre.
#[test]
fn pods_through_table_data() {
    let g = golden("render-pod", "rows.json");
    let p = PodRenderer::default();
    let objs: Vec<DynamicObject> = arr(&g["in"])
        .iter()
        .filter(|c| s(&c["name"]) != "bad-quantity")
        .map(|c| dynamic(&c["object"]))
        .collect();
    let mut td = TableData::new(Gvr::new("v1/pods"));
    td.render(
        &p,
        objs.iter().map(|raw| PodWithMetrics { raw, mx: None }),
        now(),
    )
    .expect("rendu");
    assert_eq!(td.row_count(), objs.len());
    assert!(td.rows().all(|e| e.kind == ResEvent::Add));
    assert_eq!(td.header(), &p.header(""));
    // Un pod invalide fait échouer tout le rendu, comme Hydrate en Go.
    let bad: Vec<DynamicObject> = arr(&g["in"])
        .iter()
        .filter(|c| s(&c["name"]) == "bad-quantity")
        .map(|c| dynamic(&c["object"]))
        .collect();
    let before = td.clone();
    assert!(
        td.render(
            &p,
            bad.iter().map(|raw| PodWithMetrics { raw, mx: None }),
            now()
        )
        .is_err()
    );
    assert_eq!(td, before);
}

// ----------------------------------------------------------------------------
// render-table

/// Une réponse Table JSON décodée comme `k9s_kube::list_table` (colonnes, cellules, métadonnées).
fn server_table(v: &Value) -> Table {
    let columns: Vec<ColumnDefinition> =
        serde_json::from_value(v["columnDefinitions"].clone()).expect("colonnes");
    let rows = arr(&v["rows"])
        .iter()
        .map(|row| TableRow {
            cells: row["cells"].as_array().cloned().unwrap_or_default(),
            object: row
                .get("object")
                .filter(|o| !o.is_null())
                .map(|raw| RowObject {
                    metadata: raw
                        .get("metadata")
                        .and_then(|m| serde_json::from_value::<ObjectMeta>(m.clone()).ok())
                        .unwrap_or_default(),
                    raw: raw.clone(),
                }),
        })
        .collect();
    Table {
        columns,
        rows,
        ..Table::default()
    }
}

#[test]
fn server_tables() {
    let g = golden("render-table", "tables.json");
    let mut r = Report::default();
    for (i, c) in arr(&g["in"]).iter().enumerate() {
        let name = s(&c["name"]);
        let ns = s(&c["ns"]);
        let table = server_table(&resolve(&c["table"]));
        let mut tr = TableRenderer::new();
        tr.set_table(&table, c["namespaced"].as_bool().expect("namespaced"));
        let h = tr.header();
        let want = &g["out"][i];
        r.check(format!("{name} header"), &header_json(&h), &want["header"]);
        for (j, row) in table.rows.iter().enumerate() {
            let got = rendered(&format!("{name}[{j}]"), Ok(tr.render_row(row, ns)), |re| {
                format!("{:?}", default_colorer(ns, &h, re))
            });
            r.check(format!("{name}[{j}]"), &got, &want["rows"][j]);
        }
    }
    r.finish();
}

// ----------------------------------------------------------------------------
// render-svc, render-ns, render-sec, render-cm, render-sa, render-pv, render-pvc, render-ep,
// render-eps : les renderers natifs du cœur.

/// Le nom d'un style dans les goldens : celui de la variante, ou le nom tcell d'une couleur codée
/// en dur.
fn style_name(st: RowStyle) -> String {
    match st {
        RowStyle::Named(n) => n.to_owned(),
        other => format!("{other:?}"),
    }
}

/// Exception à la comparaison mot pour mot (ADR-018) : les erreurs de `FromUnstructured` viennent
/// du convertisseur d'apimachinery, celles d'ici de serde ; seule leur présence est comparée.
fn native_golden(domain: &str, gvr: &str) {
    let g = golden(domain, "rows.json");
    let n = NativeRenderer::for_gvr(&Gvr::new(gvr)).expect("renderer natif");
    let mut r = Report::default();
    let h = n.header("");
    r.check("header", &header_json(&h), &g["header"]);
    for (i, c) in arr(&g["in"]).iter().enumerate() {
        let name = s(&c["name"]);
        let ns = s(&c["ns"]);
        let want = &g["rows"][i];
        let obj = dynamic(&c["object"]);
        match n.render(&obj, ns, now()) {
            Ok(row) => {
                let got = rendered(name, Ok(row), |re| style_name(n.color(ns, &h, re)));
                r.check(name, &got, want);
            }
            Err(e) => r.check(
                format!("{name} : erreur {e}"),
                &json!(true),
                &json!(!s(&want["error"]).is_empty()),
            ),
        }
    }
    r.finish();
}

#[test]
fn services() {
    native_golden("render-svc", "v1/services");
}

#[test]
fn namespaces() {
    native_golden("render-ns", "v1/namespaces");
}

#[test]
fn secrets() {
    native_golden("render-sec", "v1/secrets");
}

#[test]
fn config_maps() {
    native_golden("render-cm", "v1/configmaps");
}

#[test]
fn service_accounts() {
    native_golden("render-sa", "v1/serviceaccounts");
}

#[test]
fn persistent_volumes() {
    native_golden("render-pv", "v1/persistentvolumes");
}

#[test]
fn persistent_volume_claims() {
    native_golden("render-pvc", "v1/persistentvolumeclaims");
}

#[test]
fn endpoints() {
    native_golden("render-ep", "v1/endpoints");
}

#[test]
fn endpoint_slices() {
    native_golden("render-eps", "discovery.k8s.io/v1/endpointslices");
}

/// Le renderer natif de chaque ressource du cœur ; les autres passent par la Table du serveur.
#[test]
fn native_for_gvr() {
    for g in [
        "apps/v1/deployments",
        "v1/services",
        "v1/namespaces",
        "v1/secrets",
        "v1/configmaps",
        "v1/serviceaccounts",
        "v1/persistentvolumes",
        "v1/persistentvolumeclaims",
        "v1/endpoints",
        "discovery.k8s.io/v1/endpointslices",
    ] {
        assert!(NativeRenderer::for_gvr(&Gvr::new(g)).is_some(), "{g}");
    }
    for g in [
        "v1/pods",
        "events.k8s.io/v1/events",
        "v1/nodes",
        "apps/v1/statefulsets",
    ] {
        assert!(NativeRenderer::for_gvr(&Gvr::new(g)).is_none(), "{g}");
    }
}
