//! Recherche floue du filtre `-f` : port de `github.com/sahilm/fuzzy` v0.1.3 (`Find`), score
//! compris, pour garder le même ordre de résultats que k9s.
//!
//! Écarts possibles hors ASCII : `unicode.SimpleFold` est approché par `to_lowercase` /
//! `to_uppercase` à un seul caractère, et `IsLower`/`IsUpper` par `char::is_lowercase` /
//! `is_uppercase`. Les identifiants k8s sont ASCII.

const FIRST_CHAR_MATCH_BONUS: i64 = 10;
const MATCH_FOLLOWING_SEPARATOR_BONUS: i64 = 20;
const CAMEL_CASE_MATCH_BONUS: i64 = 20;
const ADJACENT_MATCH_BONUS: i64 = 5;
const UNMATCHED_LEADING_CHAR_PENALTY: i64 = -5;
const MAX_UNMATCHED_LEADING_CHAR_PENALTY: i64 = -15;

const SEPARATORS: [char; 6] = ['/', '-', '_', ' ', '.', '\\'];

/// Une chaîne qui correspond au motif.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// La chaîne.
    pub str: String,
    /// Son indice dans les données.
    pub index: usize,
    /// Positions (en octets) des caractères qui correspondent.
    pub matched_indexes: Vec<usize>,
    /// Score : plus haut = meilleur.
    pub score: i64,
}

fn single(mut it: impl Iterator<Item = char>) -> Option<char> {
    let c = it.next()?;
    it.next().is_none().then_some(c)
}

/// `equalFold` sur deux caractères.
fn equal_fold(tr: char, sr: char) -> bool {
    if tr == sr {
        return true;
    }
    let (tr, sr) = if tr < sr { (sr, tr) } else { (tr, sr) };
    if tr.is_ascii() {
        return sr.is_ascii_uppercase() && tr == sr.to_ascii_lowercase();
    }
    let lower = |c: char| single(c.to_lowercase()).unwrap_or(c);
    let upper = |c: char| single(c.to_uppercase()).unwrap_or(c);
    lower(tr) == lower(sr) || upper(tr) == upper(sr)
}

/// `isSeparator`.
fn is_separator(c: char) -> bool {
    SEPARATORS.contains(&c)
}

/// `adjacentCharBonus`.
fn adjacent_char_bonus(i: usize, last_match: usize, current_bonus: i64) -> i64 {
    if last_match == i {
        current_bonus * 2 + ADJACENT_MATCH_BONUS
    } else {
        0
    }
}

/// `Find` : les chaînes de `data` qui contiennent les caractères de `pattern` dans l'ordre, du
/// meilleur score au moins bon (tri stable).
#[must_use]
pub fn find<S: AsRef<str>>(pattern: &str, data: &[S]) -> Vec<Match> {
    if pattern.is_empty() {
        return Vec::new();
    }
    let runes: Vec<char> = pattern.chars().collect();
    let mut matches: Vec<Match> = data
        .iter()
        .enumerate()
        .filter_map(|(i, s)| match_one(&runes, s.as_ref(), i))
        .collect();
    matches.sort_by_key(|m| std::cmp::Reverse(m.score));
    matches
}

/// Le cœur de `FindFromIterNoSort` pour une chaîne.
fn match_one(runes: &[char], match_str: &str, index: usize) -> Option<Match> {
    // Le Go s'arrête au premier NUL.
    let clean = match_str.find('\0').map_or(match_str, |i| &match_str[..i]);
    let chars: Vec<(usize, char)> = clean.char_indices().collect();
    let mut matched: Vec<usize> = Vec::with_capacity(runes.len());
    let mut total: i64 = 0;
    let mut pattern_index = 0;
    let mut best_score: i64 = -1;
    let mut matched_index: Option<usize> = None;
    let mut curr_adjacent_bonus: i64 = 0;
    let mut last: char = '\0';
    let mut last_index: usize = 0;
    for (k, &(j, candidate)) in chars.iter().enumerate() {
        if equal_fold(candidate, runes[pattern_index]) {
            let mut score = 0;
            if j == 0 {
                score += FIRST_CHAR_MATCH_BONUS;
            }
            if last.is_lowercase() && candidate.is_uppercase() {
                score += CAMEL_CASE_MATCH_BONUS;
            }
            if j != 0 && is_separator(last) {
                score += MATCH_FOLLOWING_SEPARATOR_BONUS;
            }
            if let Some(&last_match) = matched.last() {
                let bonus = adjacent_char_bonus(last_index, last_match, curr_adjacent_bonus);
                score += bonus;
                curr_adjacent_bonus += bonus;
            }
            if score > best_score {
                best_score = score;
                matched_index = Some(j);
            }
        }
        let nextp = runes.get(pattern_index + 1).copied().unwrap_or('\0');
        let nextc = chars.get(k + 1).map_or('\0', |&(_, c)| c);
        // Le meilleur score s'applique quand le prochain caractère du motif arrive, ou en fin de
        // chaîne : on trouve ainsi la meilleure occurrence, pas la première.
        if (equal_fold(nextp, nextc) || nextc == '\0')
            && let Some(mi) = matched_index
        {
            if matched.is_empty() {
                let penalty =
                    i64::try_from(mi).unwrap_or(i64::MAX / 8) * UNMATCHED_LEADING_CHAR_PENALTY;
                best_score += penalty.max(MAX_UNMATCHED_LEADING_CHAR_PENALTY);
            }
            total += best_score;
            matched.push(mi);
            best_score = -1;
            matched_index = None;
            pattern_index += 1;
        }
        last_index = j;
        last = candidate;
        if pattern_index >= runes.len() {
            // Le Go continue la boucle sans plus rien apparier (le dernier caractère du motif ne
            // s'applique qu'en fin de chaîne) ; on n'arrive ici qu'au dernier caractère.
            break;
        }
    }
    // Pénalité pour chaque caractère non apparié (en octets, comme le Go).
    total += i64::try_from(matched.len()).unwrap_or(0) - i64::try_from(clean.len()).unwrap_or(0);
    (matched.len() == runes.len()).then(|| Match {
        str: match_str.to_owned(),
        index,
        matched_indexes: matched,
        score: total,
    })
}
