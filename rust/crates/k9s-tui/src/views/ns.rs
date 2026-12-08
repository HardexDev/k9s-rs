//! Les namespaces vus par les vues (`view/ns.go`, `Browser.namespaceActions`) : namespace actif,
//! favoris des touches `0`-`9`, et décoration de la vue des namespaces.
//!
//! Le contrôleur tient [`NsState`] à jour (config k9s et droits du cluster) ; les navigateurs le
//! relisent à chaque tick, sans jamais toucher à la config.

use k9s_kube::{NAMESPACE_ALL, namespaced};
use k9s_render::{ResEvent, Row, RowEvent, TableData};

/// `favNSIndicator` : marque d'un namespace favori.
pub const FAV_NS_INDICATOR: &str = "+";
/// `defaultNSIndicator` : marque du namespace actif.
pub const DEFAULT_NS_INDICATOR: &str = "(*)";

/// Ce que les vues savent des namespaces de la session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NsState {
    /// `Config.ActiveNamespace`.
    pub active: String,
    /// `Config.FavNamespaces`.
    pub favorites: Vec<String>,
    /// `CanI(all, v1/namespaces, list)` : la touche `0` (`all`) est proposée.
    pub can_list_all: bool,
}

/// `Namespace.decorate` : ajoute la ligne `all` si elle manque, puis marque les favoris (`+`)
/// et le namespace actif (`(*)`) dans la première colonne. Rien sur un tableau vide.
pub fn decorate(td: &mut TableData, st: &NsState) {
    if td.row_count() == 0 {
        return;
    }
    if td.find_row(NAMESPACE_ALL).is_none() {
        let n = td.header_count();
        let mut fields = vec![String::new(); n];
        if let Some(f) = fields.first_mut() {
            NAMESPACE_ALL.clone_into(f);
        }
        if let Some(i) = td.index_of_header("STATUS")
            && let Some(f) = fields.get_mut(i)
        {
            "Active".clone_into(f);
        }
        // En Go, `Age: time.Now()` : la ligne `all` est la plus jeune au tri par âge.
        let mut row = Row::new(NAMESPACE_ALL, fields);
        row.age = Some(jiff::Timestamp::now());
        td.add_row(RowEvent::new(ResEvent::Unchanged, row));
    }
    let events: Vec<RowEvent> = td.rows().cloned().collect();
    for (i, mut re) in events.into_iter().enumerate() {
        let (_, n) = namespaced(&re.row.id);
        let n = n.to_owned();
        if let Some(name) = re.row.fields.first_mut() {
            if st.favorites.contains(&n) {
                name.push_str(FAV_NS_INDICATOR);
            }
            if n == st.active {
                name.push_str(DEFAULT_NS_INDICATOR);
            }
        }
        re.kind = ResEvent::Unchanged;
        td.set_row(i, re);
    }
}
