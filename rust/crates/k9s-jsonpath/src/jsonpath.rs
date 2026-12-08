//! L'évaluateur (`jsonpath.go`) et les comparaisons des filtres (`template/funcs.go`).

use std::fmt;

use serde_json::Value;

use crate::{
    error::Error,
    gofmt::{self, GoNum, go_num},
    node::{Node, ParamsEntry},
    parser,
};

/// Une valeur trouvée : le `reflect.Value` de Go.
///
/// Les valeurs de l'objet sont empruntées ; les littéraux du template (`{1}`, `{"a"}`, `{true}`) et
/// les octets d'une chaîne (`{.name.*}`) gardent leur type Go, qui change les messages d'erreur et
/// les comparaisons.
#[derive(Debug, Clone, PartialEq)]
pub enum Item<'a> {
    /// Une valeur de l'objet (`interface{}`) : `null` est l'interface nil.
    Value(&'a Value),
    /// Un entier du template (`int`).
    Int(i64),
    /// Un flottant du template (`float64`).
    Float(f64),
    /// Un booléen du template.
    Bool(bool),
    /// Un texte du template, hors action ou entre guillemets.
    Text(String),
    /// Un octet d'une chaîne, rendu par `*` ou `..` (`uint8`).
    Byte(u8),
    /// L'absence de valeur (`reflect.Value{}`) : l'objet `null`, ou l'élément d'un `range` qui vaut
    /// `null` ou qui n'existe pas.
    Invalid,
}

impl<'a> Item<'a> {
    /// Ce que `reflect.ValueOf(v.Interface())` donne quand Go relance la recherche sur un élément.
    fn reflected(self) -> Self {
        match self {
            Item::Value(Value::Null) => Item::Invalid,
            other => other,
        }
    }

    fn is_nil(&self) -> bool {
        matches!(self, Item::Value(Value::Null))
    }

    /// Le `%T` de Go : `map[string]interface {}`, `int64`, `string`… ; `<nil>` pour un `null`.
    pub fn go_type(&self) -> &'static str {
        match self {
            Item::Value(v) => match v {
                Value::Null => "<nil>",
                Value::Bool(_) => "bool",
                Value::Number(n) => match go_num(n) {
                    GoNum::Int(_) => "int64",
                    GoNum::Float(_) => "float64",
                },
                Value::String(_) => "string",
                Value::Array(_) => "[]interface {}",
                Value::Object(_) => "map[string]interface {}",
            },
            Item::Int(_) => "int",
            Item::Float(_) => "float64",
            Item::Bool(_) => "bool",
            Item::Text(_) => "string",
            Item::Byte(_) => "uint8",
            Item::Invalid => "invalid",
        }
    }

    /// La chaîne, pour une valeur ou un texte de type `string`.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Item::Value(Value::String(s)) => Some(s),
            Item::Text(s) => Some(s),
            _ => None,
        }
    }

    /// `json.Marshal` de la valeur. Go panique sur [`Item::Invalid`].
    pub fn to_json(&self) -> Result<String, Error> {
        let mut out = String::new();
        self.write_json(&mut out, None, 0)?;
        Ok(out)
    }

    fn write_json(
        &self,
        out: &mut String,
        indent: Option<&str>,
        depth: usize,
    ) -> Result<(), Error> {
        match self {
            Item::Value(v) => gofmt::write_json(out, v, indent, depth),
            Item::Int(i) => out.push_str(&i.to_string()),
            Item::Byte(b) => out.push_str(&b.to_string()),
            Item::Float(f) => out.push_str(&gofmt::float_json(*f)),
            Item::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Item::Text(s) => gofmt::write_json_str(out, s),
            Item::Invalid => return Err(zero_value("Interface")),
        }
        Ok(())
    }

    /// `evalToText` : le texte d'une valeur qui n'est ni une map ni un tableau.
    fn text(&self) -> String {
        match self {
            Item::Value(Value::Null) => "null".to_string(),
            Item::Invalid => "<no value>".to_string(),
            other => other.to_string(),
        }
    }
}

/// Le `%v` de `fmt` : `map[a:1 b:x]`, `[1 2]`, `<nil>`, flottants au format `%g` de Go.
impl fmt::Display for Item<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Item::Value(v) => {
                let mut s = String::new();
                gofmt::write_v(&mut s, v);
                f.write_str(&s)
            }
            Item::Int(i) => write!(f, "{i}"),
            Item::Float(x) => f.write_str(&gofmt::float_v(*x)),
            Item::Bool(b) => write!(f, "{b}"),
            Item::Text(s) => f.write_str(s),
            Item::Byte(b) => write!(f, "{b}"),
            Item::Invalid => f.write_str("<invalid reflect.Value>"),
        }
    }
}

fn zero_value(method: &str) -> Error {
    Error::panic(format!(
        "reflect: call of reflect.Value.{method} on zero Value"
    ))
}

/// Un template JSONPath de client-go (`jsonpath.JSONPath`).
///
/// ```
/// use k9s_jsonpath::JsonPath;
///
/// let pod = serde_json::json!({"metadata": {"name": "nginx"}});
/// let mut jp = JsonPath::new("column0").allow_missing_keys(true);
/// jp.parse("{.metadata.name}").unwrap();
/// assert_eq!(jp.execute(&pod).unwrap(), "nginx");
/// ```
#[derive(Debug, Clone)]
pub struct JsonPath {
    name: String,
    root: Option<Vec<Node>>,
    allow_missing_keys: bool,
    output_json: bool,
}

impl JsonPath {
    /// `jsonpath.New(name)` : le nom apparaît seulement dans l'erreur d'un template non parsé.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            root: None,
            allow_missing_keys: false,
            output_json: false,
        }
    }

    /// Une clé absente donne un résultat vide au lieu de l'erreur `x is not found`.
    #[must_use]
    pub fn allow_missing_keys(mut self, allow: bool) -> Self {
        self.allow_missing_keys = allow;
        self
    }

    /// `PrintResults` écrit chaque groupe en tableau JSON indenté.
    pub fn enable_json_output(&mut self, v: bool) {
        self.output_json = v;
    }

    /// Parse le template. En cas d'erreur, le template précédent est perdu, comme en Go :
    /// [`JsonPath::find_results`] répond alors `<name> is an incomplete jsonpath template`.
    pub fn parse(&mut self, text: &str) -> Result<(), Error> {
        let root = parser::parse(text);
        self.root = root.as_ref().ok().cloned();
        root.map(|_| ())
    }

    /// Les valeurs trouvées, par groupe : un groupe par nœud du template (texte ou action) et par
    /// élément d'un `range`.
    ///
    /// Contrairement à Go, qui remplace l'arbre pendant un `range`, l'appel ne modifie rien : un
    /// `JsonPath` sert plusieurs fois.
    pub fn find_results<'a>(&self, data: &'a Value) -> Result<Vec<Vec<Item<'a>>>, Error> {
        let Some(nodes) = &self.root else {
            return Err(Error::new(format!(
                "{} is an incomplete jsonpath template",
                self.name
            )));
        };
        let mut run = Run {
            nodes,
            allow_missing_keys: self.allow_missing_keys,
            ..Run::default()
        };
        run.find_results(Item::Value(data).reflected(), 0)
    }

    /// Écrit un groupe : maps et tableaux en JSON, le reste en texte, séparés par une espace.
    pub fn print_results(&self, out: &mut String, results: &[Item<'_>]) -> Result<(), Error> {
        if self.output_json {
            // Go lit chaque valeur (`Interface()`) avant d'écrire quoi que ce soit.
            if results.iter().any(|r| matches!(r, Item::Invalid)) {
                return Err(zero_value("Interface"));
            }
            let items = results.iter().map(|r| {
                move |out: &mut String| {
                    let _ = r.write_json(out, Some("    "), 1);
                }
            });
            gofmt::write_seq(out, ('[', ']'), items, Some("    "), 0);
            out.push('\n');
            return Ok(());
        }
        for (i, r) in results.iter().enumerate() {
            match r {
                Item::Value(v @ (Value::Object(_) | Value::Array(_))) => {
                    gofmt::write_json(out, v, None, 0)
                }
                other => out.push_str(&other.text()),
            }
            if i + 1 != results.len() {
                out.push(' ');
            }
        }
        Ok(())
    }

    /// `Execute` : `find_results` puis `print_results` de chaque groupe.
    pub fn execute(&self, data: &Value) -> Result<String, Error> {
        let mut out = String::new();
        for g in self.find_results(data)? {
            self.print_results(&mut out, &g)?;
        }
        Ok(out)
    }
}

/// Une évaluation en échec garde, comme en Go, la valeur renvoyée avec l'erreur : un filtre
/// `exists` l'utilise.
struct Failed<'a> {
    partial: Vec<Item<'a>>,
    error: Error,
}

type Eval<'a> = Result<Vec<Item<'a>>, Failed<'a>>;

fn failed<'a>(partial: Vec<Item<'a>>, error: impl Into<String>) -> Failed<'a> {
    Failed {
        partial,
        error: Error::new(error),
    }
}

/// L'état d'une évaluation : les compteurs de `range`/`end` du `JSONPath` de Go. `last_end` est
/// l'index, dans la racine, du dernier `{end}` rencontré (Go compare des adresses de nœuds).
#[derive(Default)]
struct Run<'p> {
    nodes: &'p [Node],
    allow_missing_keys: bool,
    begin_range: usize,
    in_range: usize,
    end_range: usize,
    last_end: Option<usize>,
}

impl Run<'_> {
    /// `FindResults` sur les nœuds de la racine à partir de `start`.
    fn find_results<'a>(
        &mut self,
        data: Item<'a>,
        start: usize,
    ) -> Result<Vec<Vec<Item<'a>>>, Error> {
        let nodes = &self.nodes[start..];
        let mut full = Vec::new();
        let mut i = 0;
        while i < nodes.len() {
            let results = self
                .walk(vec![data.clone()], &nodes[i])
                .map_err(|f| f.error)?;

            // Un {end} ferme le bloc courant.
            if self.end_range > 0 && self.end_range <= self.in_range {
                self.end_range -= 1;
                self.last_end = Some(start + i);
                break;
            }
            // Un {range …} relance la recherche sur chaque résultat, avec les nœuds qui suivent.
            if self.begin_range > 0 {
                self.begin_range -= 1;
                self.in_range += 1;
                if results.is_empty() {
                    // Sans résultat, les nœuds du bloc passent quand même, pour trouver le {end}.
                    self.find_results(Item::Invalid, start + i + 1)?;
                } else {
                    for value in results {
                        // Go relance sur `value.Interface()`, qui panique sur une valeur absente.
                        if matches!(value, Item::Invalid) {
                            return Err(zero_value("Interface"));
                        }
                        let next = self.find_results(value.reflected(), start + i + 1)?;
                        full.extend(next);
                    }
                }
                self.in_range -= 1;
                if let Some(k) = (i + 1..nodes.len()).find(|&k| Some(start + k) == self.last_end) {
                    i = k;
                }
                i += 1;
                continue;
            }
            full.push(results);
            i += 1;
        }
        Ok(full)
    }

    fn walk<'a>(&mut self, input: Vec<Item<'a>>, node: &Node) -> Eval<'a> {
        let n = input.len();
        match node {
            Node::List(nodes) => self.eval_list(input, nodes),
            Node::Text(t) => Ok(vec![Item::Text(t.clone())]),
            Node::Field(name) => self.eval_field(input, name),
            Node::Array(params) => eval_array(input, params),
            Node::Filter {
                left,
                right,
                operator,
            } => self.eval_filter(input, left, right, operator),
            Node::Int(i) => Ok(vec![Item::Int(*i); n]),
            Node::Float(f) => Ok(vec![Item::Float(*f); n]),
            Node::Bool(b) => Ok(vec![Item::Bool(*b); n]),
            Node::Wildcard => Ok(input.iter().flat_map(children).collect()),
            Node::Recursive => Ok(eval_recursive(input)),
            Node::Union(lists) => self.eval_union(input, lists),
            Node::Identifier(name) => self.eval_identifier(input, name),
        }
    }

    fn eval_list<'a>(&mut self, input: Vec<Item<'a>>, nodes: &[Node]) -> Eval<'a> {
        nodes.iter().try_fold(input, |cur, n| self.walk(cur, n))
    }

    fn eval_identifier<'a>(&mut self, input: Vec<Item<'a>>, name: &str) -> Eval<'a> {
        match name {
            "range" => {
                self.begin_range += 1;
                Ok(input)
            }
            "end" if self.in_range > 0 => {
                self.end_range += 1;
                Ok(Vec::new())
            }
            "end" => Err(failed(Vec::new(), "not in range, nothing to end")),
            _ => Err(failed(input, format!("unrecognized identifier {name}"))),
        }
    }

    fn eval_union<'a>(&mut self, input: Vec<Item<'a>>, lists: &[Node]) -> Eval<'a> {
        let mut result = Vec::new();
        for l in lists {
            match self.walk(input.clone(), l) {
                Ok(t) => result.extend(t),
                Err(f) => {
                    return Err(Failed {
                        partial: input,
                        error: f.error,
                    });
                }
            }
        }
        Ok(result)
    }

    /// Une clé de map ; les autres valeurs ne donnent rien.
    fn eval_field<'a>(&mut self, input: Vec<Item<'a>>, name: &str) -> Eval<'a> {
        if input.is_empty() {
            return Ok(input);
        }
        let results: Vec<_> = input
            .iter()
            .filter_map(|v| match *v {
                Item::Value(Value::Object(m)) => m.get(name).map(Item::Value),
                _ => None,
            })
            .collect();
        if results.is_empty() && !self.allow_missing_keys {
            return Err(failed(results, format!("{name} is not found")));
        }
        Ok(results)
    }

    fn eval_filter<'a>(
        &mut self,
        input: Vec<Item<'a>>,
        left: &Node,
        right: &Node,
        op: &str,
    ) -> Eval<'a> {
        let mut results = Vec::new();
        for idx in 0..input.len() {
            let arr = match input[idx] {
                Item::Value(Value::Array(a)) => a,
                ref other => {
                    let msg = format!("{other} is not array or slice and cannot be filtered");
                    return Err(failed(input, msg));
                }
            };
            for elem in arr {
                let temp = vec![Item::Value(elem)];
                let lefts = self.walk(temp.clone(), left);
                if op == "exists" {
                    let lefts = lefts.unwrap_or_else(|f| f.partial);
                    if !lefts.is_empty() {
                        results.push(Item::Value(elem));
                    }
                    continue;
                }
                let lefts = match lefts {
                    Ok(l) => l,
                    Err(f) => {
                        return Err(Failed {
                            partial: input,
                            error: f.error,
                        });
                    }
                };
                let left = match lefts.as_slice() {
                    [] => continue,
                    [one] => one.clone(),
                    _ => return Err(failed(input, "can only compare one element at a time")),
                };
                let rights = match self.walk(temp, right) {
                    Ok(r) => r,
                    Err(f) => {
                        return Err(Failed {
                            partial: input,
                            error: f.error,
                        });
                    }
                };
                let right = match rights.as_slice() {
                    [] => continue,
                    [one] => one,
                    _ => return Err(failed(input, "can only compare one element at a time")),
                };
                let pass = match op {
                    "<" => less(&left, right),
                    ">" => greater(&left, right),
                    "==" => equal(&left, right),
                    "!=" => equal(&left, right).map(|eq| !eq),
                    "<=" => less_equal(&left, right),
                    ">=" => less(&left, right).map(|lt| !lt),
                    _ => {
                        return Err(failed(
                            results,
                            format!("unrecognized filter operator {op}"),
                        ));
                    }
                };
                match pass {
                    Ok(true) => results.push(Item::Value(elem)),
                    Ok(false) => {}
                    Err(error) => {
                        return Err(Failed {
                            partial: results,
                            error,
                        });
                    }
                }
            }
        }
        Ok(results)
    }
}

/// Index et tranches, avec les bornes et les erreurs de Go.
fn eval_array<'a>(input: Vec<Item<'a>>, params: &[ParamsEntry; 3]) -> Eval<'a> {
    let mut result = Vec::new();
    for idx in 0..input.len() {
        let arr = match input[idx] {
            Item::Value(Value::Null) => continue,
            Item::Value(Value::Array(a)) => a,
            Item::Invalid => {
                return Err(Failed {
                    partial: input,
                    error: zero_value("Type"),
                });
            }
            ref other => {
                let msg = format!("{} is not array or slice", other.go_type());
                return Err(failed(input, msg));
            }
        };
        let len = i64::try_from(arr.len()).unwrap_or(i64::MAX);
        let mut p = *params;
        if !p[0].known {
            p[0].value = 0;
        }
        if p[0].value < 0 {
            p[0].value = p[0].value.wrapping_add(len);
        }
        if !p[1].known {
            p[1].value = len;
        }
        if p[1].value < 0 || (p[1].value == 0 && p[1].derived) {
            p[1].value = p[1].value.wrapping_add(len);
        }
        let (start, end) = (p[0].value, p[1].value);
        // Zéro élément demandé : Go s'arrête là, sans lire les entrées suivantes.
        if start == end {
            return Ok(result);
        }
        if start >= len || start < 0 {
            return Err(failed(
                input,
                format!("array index out of bounds: index {start}, length {len}"),
            ));
        }
        if end > len || end < 0 {
            let last = end.wrapping_sub(1);
            return Err(failed(
                input,
                format!("array index out of bounds: index {last}, length {len}"),
            ));
        }
        if start > end {
            let msg = format!("starting index {start} is greater than ending index {end}");
            return Err(failed(input, msg));
        }
        let step = if p[2].known {
            if p[2].value <= 0 {
                return Err(failed(input, "step must be > 0"));
            }
            usize::try_from(p[2].value).unwrap_or(usize::MAX)
        } else {
            1
        };
        let (start, end) = (
            usize::try_from(start).unwrap_or(0),
            usize::try_from(end).unwrap_or(0),
        );
        result.extend(arr[start..end].iter().step_by(step).map(Item::Value));
    }
    Ok(result)
}

/// Le contenu d'une valeur : valeurs d'une map (dans l'ordre de la `Map`, aléatoire en Go),
/// éléments d'un tableau, octets d'une chaîne.
fn children<'a>(v: &Item<'a>) -> Vec<Item<'a>> {
    match *v {
        Item::Value(Value::Object(m)) => m.values().map(Item::Value).collect(),
        Item::Value(Value::Array(a)) => a.iter().map(Item::Value).collect(),
        Item::Value(Value::String(s)) => s.bytes().map(Item::Byte).collect(),
        Item::Text(ref s) => s.bytes().map(Item::Byte).collect(),
        _ => Vec::new(),
    }
}

/// `..` : chaque valeur qui a un contenu, puis son contenu, récursivement.
fn eval_recursive(input: Vec<Item<'_>>) -> Vec<Item<'_>> {
    let mut result = Vec::new();
    for v in input {
        if v.is_nil() {
            continue;
        }
        let kids = children(&v);
        if !kids.is_empty() {
            result.push(v);
            result.extend(eval_recursive(kids));
        }
    }
    result
}

/// Le `basicKind` de `template/funcs.go`.
#[derive(Clone, Copy)]
enum Basic<'b> {
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    Str(&'b str),
}

const BAD_TYPE: &str = "invalid type for comparison";
const BAD_CMP: &str = "incompatible types for comparison";

fn basic<'b>(it: &'b Item<'_>) -> Result<Basic<'b>, Error> {
    Ok(match it {
        Item::Value(Value::Bool(b)) | Item::Bool(b) => Basic::Bool(*b),
        Item::Value(Value::Number(n)) => match go_num(n) {
            GoNum::Int(i) => Basic::Int(i),
            GoNum::Float(f) => Basic::Float(f),
        },
        Item::Value(Value::String(s)) | Item::Text(s) => Basic::Str(s),
        Item::Value(_) => return Err(Error::new(BAD_TYPE)),
        Item::Int(i) => Basic::Int(*i),
        Item::Float(f) => Basic::Float(*f),
        Item::Byte(b) => Basic::Uint(u64::from(*b)),
        Item::Invalid => return Err(zero_value("Interface")),
    })
}

fn equal(a: &Item<'_>, b: &Item<'_>) -> Result<bool, Error> {
    Ok(match (basic(a)?, basic(b)?) {
        (Basic::Bool(x), Basic::Bool(y)) => x == y,
        (Basic::Int(x), Basic::Int(y)) => x == y,
        (Basic::Uint(x), Basic::Uint(y)) => x == y,
        (Basic::Float(x), Basic::Float(y)) => x == y,
        (Basic::Str(x), Basic::Str(y)) => x == y,
        (Basic::Int(i), Basic::Uint(u)) | (Basic::Uint(u), Basic::Int(i)) => {
            u64::try_from(i) == Ok(u)
        }
        _ => return Err(Error::new(BAD_CMP)),
    })
}

fn less(a: &Item<'_>, b: &Item<'_>) -> Result<bool, Error> {
    Ok(match (basic(a)?, basic(b)?) {
        (Basic::Bool(_), Basic::Bool(_)) => return Err(Error::new(BAD_TYPE)),
        (Basic::Int(x), Basic::Int(y)) => x < y,
        (Basic::Uint(x), Basic::Uint(y)) => x < y,
        (Basic::Float(x), Basic::Float(y)) => x < y,
        (Basic::Str(x), Basic::Str(y)) => x < y,
        (Basic::Int(i), Basic::Uint(u)) => u64::try_from(i).map_or(true, |i| i < u),
        (Basic::Uint(u), Basic::Int(i)) => u64::try_from(i).is_ok_and(|i| u < i),
        _ => return Err(Error::new(BAD_CMP)),
    })
}

fn less_equal(a: &Item<'_>, b: &Item<'_>) -> Result<bool, Error> {
    Ok(less(a, b)? || equal(a, b)?)
}

fn greater(a: &Item<'_>, b: &Item<'_>) -> Result<bool, Error> {
    less_equal(a, b).map(|le| !le)
}
