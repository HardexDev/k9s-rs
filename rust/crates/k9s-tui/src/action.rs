//! Registre des actions clavier (`internal/ui/action.go`) et raccourcis du menu
//! (`internal/model/menu_hint.go`).
//!
//! En Go, une action porte un `func(*tcell.EventKey) *tcell.EventKey`. Ici elle porte un
//! identifiant `A` choisi par la vue (en général une enum) : la vue fait le `match` elle-même,
//! sans fermeture qui capture son état.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::key::Key;

/// Nom du pseudo-namespace « tous » (`client.NamespaceAll`).
pub const NAMESPACE_ALL: &str = "all";

/// Options d'une action (`ui.ActionOpts`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ActionOpts {
    /// Affichée dans le menu.
    pub visible: bool,
    /// Partagée entre les vues : jamais affichée dans le menu.
    pub shared: bool,
    /// Vient d'un plugin.
    pub plugin: bool,
    /// Vient d'un hotkey.
    pub hotkey: bool,
    /// Modifie le cluster : retirée en lecture seule.
    pub dangerous: bool,
}

/// Une action clavier (`ui.KeyAction`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyAction<A> {
    /// Texte du menu.
    pub description: String,
    /// Identifiant du traitement.
    pub action: A,
    /// Options.
    pub opts: ActionOpts,
}

impl<A> KeyAction<A> {
    /// `NewKeyAction`.
    pub fn new(description: impl Into<String>, action: A, visible: bool) -> Self {
        Self::with_opts(
            description,
            action,
            ActionOpts {
                visible,
                ..ActionOpts::default()
            },
        )
    }

    /// `NewSharedKeyAction`.
    pub fn shared(description: impl Into<String>, action: A, visible: bool) -> Self {
        Self::with_opts(
            description,
            action,
            ActionOpts {
                visible,
                shared: true,
                ..ActionOpts::default()
            },
        )
    }

    /// `NewKeyActionWithOpts`.
    pub fn with_opts(description: impl Into<String>, action: A, opts: ActionOpts) -> Self {
        Self {
            description: description.into(),
            action,
            opts,
        }
    }
}

/// Touches → actions (`ui.KeyActions`). Pas de verrou : un seul thread possède l'état.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyActions<A> {
    actions: HashMap<Key, KeyAction<A>>,
}

impl<A> Default for KeyActions<A> {
    fn default() -> Self {
        Self {
            actions: HashMap::new(),
        }
    }
}

impl<A> FromIterator<(Key, KeyAction<A>)> for KeyActions<A> {
    fn from_iter<T: IntoIterator<Item = (Key, KeyAction<A>)>>(iter: T) -> Self {
        Self {
            actions: iter.into_iter().collect(),
        }
    }
}

impl<A> KeyActions<A> {
    /// `NewKeyActions`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `Get`.
    #[must_use]
    pub fn get(&self, key: Key) -> Option<&KeyAction<A>> {
        self.actions.get(&key)
    }

    /// `Len`.
    #[must_use]
    pub fn len(&self) -> usize {
        self.actions.len()
    }

    /// Aucune action.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    /// `Add` : remplace l'action déjà liée à la touche.
    pub fn add(&mut self, key: Key, action: KeyAction<A>) {
        self.actions.insert(key, action);
    }

    /// `Bulk`.
    pub fn bulk(&mut self, aa: impl IntoIterator<Item = (Key, KeyAction<A>)>) {
        self.actions.extend(aa);
    }

    /// `Merge` (et `Set`, identique en Go) : les actions de `aa` l'emportent.
    pub fn merge(&mut self, aa: &Self)
    where
        A: Clone,
    {
        self.bulk(aa.actions.iter().map(|(k, v)| (*k, v.clone())));
    }

    /// `Reset` : vide puis fusionne.
    pub fn reset(&mut self, aa: &Self)
    where
        A: Clone,
    {
        self.clear();
        self.merge(aa);
    }

    /// `Clear`.
    pub fn clear(&mut self) {
        self.actions.clear();
    }

    /// `ClearDanger` : retire les actions dangereuses (mode lecture seule).
    pub fn clear_danger(&mut self) {
        self.actions.retain(|_, v| !v.opts.dangerous);
    }

    /// `Delete`.
    pub fn delete(&mut self, keys: &[Key]) {
        for k in keys {
            self.actions.remove(k);
        }
    }

    /// Retire les actions qui vérifient `f` (`Range` + `Delete` en Go, pour les hotkeys et
    /// plugins rechargés).
    pub fn remove_if(&mut self, mut f: impl FnMut(&KeyAction<A>) -> bool) {
        self.actions.retain(|_, v| !f(v));
    }

    /// `Range`, dans l'ordre des codes tcell.
    pub fn iter(&self) -> impl Iterator<Item = (Key, &KeyAction<A>)> {
        let mut kk: Vec<Key> = self.actions.keys().copied().collect();
        kk.sort_by_key(|k| (k.code(), *k));
        kk.into_iter().map(|k| (k, &self.actions[&k]))
    }

    /// `Hints` : les actions non partagées, dans l'ordre des codes tcell. Une touche sans nom
    /// est ignorée (Go la journalise).
    #[must_use]
    pub fn hints(&self) -> Vec<MenuHint> {
        self.iter()
            .filter(|(_, a)| !a.opts.shared)
            .filter_map(|(k, a)| {
                Some(MenuHint {
                    mnemonic: k.name()?,
                    description: a.description.clone(),
                    visible: a.opts.visible,
                })
            })
            .collect()
    }
}

/// Un raccourci du menu (`model.MenuHint`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuHint {
    /// Nom de la touche (`Ctrl-D`, `0`, `Shift-F`…).
    pub mnemonic: String,
    /// Description.
    pub description: String,
    /// Affiché ou non.
    pub visible: bool,
}

impl MenuHint {
    /// Raccourci visible.
    pub fn new(mnemonic: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            mnemonic: mnemonic.into(),
            description: description.into(),
            visible: true,
        }
    }

    /// `IsBlank` : case vide du tableau du menu.
    #[must_use]
    pub fn is_blank(&self) -> bool {
        self.mnemonic.is_empty() && self.description.is_empty() && !self.visible
    }
}

/// `strconv.Atoi` : entier décimal signé, sans espace.
pub(crate) fn atoi(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `MenuHints.Less` : raccourcis numériques d'abord (par valeur), puis par description.
#[must_use]
pub fn cmp_hints(a: &MenuHint, b: &MenuHint) -> Ordering {
    match (atoi(&a.mnemonic), atoi(&b.mnemonic)) {
        (Some(n), Some(m)) => n.cmp(&m),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.description.cmp(&b.description),
    }
}

/// `sort.Sort(MenuHints)`. Tri stable ici, instable en Go : l'ordre de deux raccourcis de même
/// description peut différer.
pub fn sort_hints(hh: &mut [MenuHint]) {
    hh.sort_by(cmp_hints);
}

/// Touches numériques des namespaces favoris (`Browser.namespaceActions`) : `0` pour `all` si
/// l'utilisateur peut lister tous les namespaces, puis les favoris (sauf `all`) sur les chiffres
/// suivants, jusqu'à `9`. Les favoris en trop sont ignorés (Go les journalise).
#[must_use]
pub fn favorite_namespace_keys(can_list_all: bool, favorites: &[String]) -> Vec<(Key, String)> {
    let mut out = Vec::new();
    let mut index = 0_u8;
    if can_list_all {
        out.push((Key::Char('0'), NAMESPACE_ALL.to_owned()));
        index = 1;
    }
    for ns in favorites.iter().filter(|ns| *ns != NAMESPACE_ALL) {
        if index > 9 {
            break;
        }
        out.push((Key::Char(char::from(b'0' + index)), ns.clone()));
        index += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Act {
        Delete,
        Describe,
        Logs,
        Quit,
    }

    fn sample() -> KeyActions<Act> {
        [
            (Key::Ctrl('d'), KeyAction::new("Delete", Act::Delete, true)),
            (
                Key::Char('d'),
                KeyAction::new("Describe", Act::Describe, true),
            ),
            (Key::Char('l'), KeyAction::new("Logs", Act::Logs, false)),
            (Key::Ctrl('c'), KeyAction::shared("Quit", Act::Quit, false)),
            (Key::Char(':'), KeyAction::new("Cmd", Act::Quit, false)),
        ]
        .into_iter()
        .collect()
    }

    #[test]
    fn hints_ordre_tcell_sans_partagees_ni_touches_sans_nom() {
        let hh = sample().hints();
        let got: Vec<(&str, &str, bool)> = hh
            .iter()
            .map(|h| (h.mnemonic.as_str(), h.description.as_str(), h.visible))
            .collect();
        assert_eq!(
            got,
            [
                ("Ctrl-D", "Delete", true),
                ("d", "Describe", true),
                ("l", "Logs", false),
            ]
        );
    }

    #[test]
    fn ajout_fusion_suppression() {
        let mut aa = sample();
        assert_eq!(aa.len(), 5);
        assert_eq!(
            aa.get(Key::Char('d')).map(|a| a.action),
            Some(Act::Describe)
        );

        let mut other = KeyActions::new();
        other.add(Key::Char('d'), KeyAction::new("Other", Act::Logs, true));
        aa.merge(&other);
        assert_eq!(aa.get(Key::Char('d')).map(|a| a.action), Some(Act::Logs));

        aa.delete(&[Key::Char('d'), Key::Char('l')]);
        assert!(aa.get(Key::Char('d')).is_none());
        assert_eq!(aa.len(), 3);

        aa.reset(&other);
        assert_eq!(aa.len(), 1);
        aa.clear();
        assert!(aa.is_empty());
    }

    #[test]
    fn actions_dangereuses_retirees() {
        let mut aa = sample();
        aa.add(
            Key::Char('k'),
            KeyAction::with_opts(
                "Kill",
                Act::Delete,
                ActionOpts {
                    visible: true,
                    dangerous: true,
                    ..ActionOpts::default()
                },
            ),
        );
        aa.clear_danger();
        assert!(aa.get(Key::Char('k')).is_none());
        assert_eq!(aa.len(), 5);
    }

    #[test]
    fn tri_des_hints() {
        let mut hh = vec![
            MenuHint::new("b", "Zed"),
            MenuHint::new("2", "kube-system"),
            MenuHint::new("a", "Alpha"),
            MenuHint::new("0", "all"),
            MenuHint::new("10", "ten"),
        ];
        sort_hints(&mut hh);
        let got: Vec<&str> = hh.iter().map(|h| h.mnemonic.as_str()).collect();
        assert_eq!(got, ["0", "2", "10", "a", "b"]);
    }

    #[test]
    fn namespaces_favoris() {
        let favs: Vec<String> = ["default", "all", "kube-system"].map(String::from).to_vec();
        assert_eq!(
            favorite_namespace_keys(true, &favs),
            [
                (Key::Char('0'), "all".to_owned()),
                (Key::Char('1'), "default".to_owned()),
                (Key::Char('2'), "kube-system".to_owned()),
            ]
        );
        assert_eq!(
            favorite_namespace_keys(false, &favs)[0],
            (Key::Char('0'), "default".to_owned())
        );
        let many: Vec<String> = (0..12).map(|i| format!("ns{i}")).collect();
        let keys = favorite_namespace_keys(true, &many);
        assert_eq!(keys.len(), 10);
        assert_eq!(keys[9], (Key::Char('9'), "ns8".to_owned()));
    }
}
