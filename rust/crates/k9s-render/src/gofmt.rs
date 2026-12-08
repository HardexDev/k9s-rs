//! `fmt.Sprintf("%v", c)` sur une cellule de Table décodée par le client REST de k8s
//! (`sigs.k8s.io/json` : entiers en `int64`, autres nombres en `float64`).

use serde_json::Value;

/// Le texte d'une cellule comme `%v` en Go : `true`, `42`, `1.5`, `1e+21`, `[a b]`, `map[k:v]`,
/// `<nil>` (seulement à l'intérieur d'une liste ou d'un objet : une cellule nulle est vide).
#[must_use]
pub fn go_value(v: &Value) -> String {
    match v {
        Value::Null => "<nil>".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64().filter(|&u| i64::try_from(u).is_ok()) {
                u.to_string()
            } else {
                format_g(n.as_f64().unwrap_or(f64::NAN))
            }
        }
        Value::String(s) => s.clone(),
        Value::Array(a) => {
            let items: Vec<String> = a.iter().map(go_value).collect();
            format!("[{}]", items.join(" "))
        }
        Value::Object(m) => {
            let mut kv: Vec<(&String, &Value)> = m.iter().collect();
            kv.sort_by(|a, b| a.0.cmp(b.0));
            let items: Vec<String> = kv
                .into_iter()
                .map(|(k, v)| format!("{k}:{}", go_value(v)))
                .collect();
            format!("map[{}]", items.join(" "))
        }
    }
}

/// `strconv.FormatFloat(f, 'g', -1, 64)` : chiffres les plus courts, notation exponentielle si
/// l'exposant décimal est `< -4` ou `>= 6` (précision 6 quand elle est « la plus courte »).
fn format_g(f: f64) -> String {
    if f.is_nan() {
        return "NaN".to_owned();
    }
    if f.is_infinite() {
        return if f > 0.0 { "+Inf" } else { "-Inf" }.to_owned();
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0" } else { "0" }.to_owned();
    }
    // `{:e}` donne la représentation la plus courte qui relit la même valeur : « 1.2345e8 ».
    let sci = format!("{:e}", f.abs());
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits: String = mant.chars().filter(char::is_ascii_digit).collect();
    let exp: i32 = exp.parse().unwrap_or(0);
    let sign = if f < 0.0 { "-" } else { "" };
    let nd = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    if !(-4..6).contains(&exp) {
        let (first, rest) = digits.split_at(1);
        let dot = if rest.is_empty() { "" } else { "." };
        let esign = if exp < 0 { '-' } else { '+' };
        return format!("{sign}{first}{dot}{rest}e{esign}{:02}", exp.unsigned_abs());
    }
    // %f avec juste les chiffres utiles ; dp = position de la virgule.
    let dp = exp + 1;
    let s = if dp <= 0 {
        let zeros = "0".repeat(usize::try_from(-dp).unwrap_or(0));
        format!("0.{zeros}{digits}")
    } else if dp >= nd {
        let zeros = "0".repeat(usize::try_from(dp - nd).unwrap_or(0));
        format!("{digits}{zeros}")
    } else {
        let (int, frac) = digits.split_at(usize::try_from(dp).unwrap_or(0));
        format!("{int}.{frac}")
    };
    format!("{sign}{s}")
}

#[cfg(test)]
mod tests {
    use super::format_g;

    #[test]
    fn floats_like_go() {
        for (f, want) in [
            (1.5, "1.5"),
            (0.25, "0.25"),
            (1e21, "1e+21"),
            (0.000_012, "1.2e-05"),
            (123_456_789.5, "1.234567895e+08"),
            (1.0, "1"),
            (100_000.0, "100000"),
            (1_000_000.0, "1e+06"),
            (0.0001, "0.0001"),
            (-2.5, "-2.5"),
            (1e100, "1e+100"),
        ] {
            assert_eq!(format_g(f), want, "{f}");
        }
    }
}
