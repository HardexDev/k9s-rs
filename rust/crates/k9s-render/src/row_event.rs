//! Événements de ligne (`model1/row_event.go`) : chaque ligne d'un tableau porte le genre de son
//! dernier changement et ses deltas.
//!
//! Non porté, faute d'appelant hors de `model1` en Go : `Labelize`, `Customize`, `Diff`,
//! `ExtractHeaderLabels`.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::delta::DeltaRow;
use crate::row::Row;
use crate::sort::less_row;

/// Genre d'un événement de ligne (`ResEvent`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ResEvent {
    /// `EventUnchanged`.
    #[default]
    Unchanged,
    /// `EventAdd`.
    Add,
    /// `EventUpdate`.
    Update,
    /// `EventDelete`.
    Delete,
    /// `EventClear` : la pile a été vidée.
    Clear,
}

/// Une ligne et son dernier changement.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowEvent {
    /// Genre du changement.
    pub kind: ResEvent,
    /// La ligne.
    pub row: Row,
    /// Anciennes valeurs des cellules changées (mise à jour seulement).
    pub deltas: DeltaRow,
}

impl RowEvent {
    /// `NewRowEvent`.
    #[must_use]
    pub fn new(kind: ResEvent, row: Row) -> Self {
        Self {
            kind,
            row,
            deltas: DeltaRow::default(),
        }
    }

    /// `NewRowEventWithDeltas` : une mise à jour.
    #[must_use]
    pub fn with_deltas(row: Row, deltas: DeltaRow) -> Self {
        Self {
            kind: ResEvent::Update,
            row,
            deltas,
        }
    }
}

/// Les événements d'un tableau, dans l'ordre d'affichage, indexés par identifiant de ligne.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowEvents {
    events: Vec<RowEvent>,
    index: HashMap<String, usize>,
}

impl RowEvents {
    /// Une collection vide.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `NewRowEventsWithEvts`.
    #[must_use]
    pub fn from_events(ee: impl IntoIterator<Item = RowEvent>) -> Self {
        let mut r = Self::new();
        for e in ee {
            r.add(e);
        }
        r
    }

    fn reindex(&mut self) {
        for (i, e) in self.events.iter().enumerate() {
            self.index.insert(e.row.id.clone(), i);
        }
    }

    /// `At`.
    #[must_use]
    pub fn at(&self, i: usize) -> Option<&RowEvent> {
        self.events.get(i)
    }

    /// `Set` : remplace l'événement `i`.
    ///
    /// # Panics
    /// Si `i` est hors limites, comme le Go.
    pub fn set(&mut self, i: usize, re: RowEvent) {
        self.index.insert(re.row.id.clone(), i);
        self.events[i] = re;
    }

    /// `Add` : ajoute à la fin.
    pub fn add(&mut self, re: RowEvent) {
        self.index.insert(re.row.id.clone(), self.events.len());
        self.events.push(re);
    }

    /// `Upsert` : remplace l'événement de même identifiant, ou ajoute.
    pub fn upsert(&mut self, re: RowEvent) {
        match self.find_index(&re.row.id) {
            Some(i) => self.events[i] = re,
            None => self.add(re),
        }
    }

    /// `DeleteBatch` : retire les lignes `fqns` en une passe.
    pub fn delete_batch<S: AsRef<str>>(&mut self, fqns: &[S]) {
        let mut victims = Vec::with_capacity(fqns.len());
        for f in fqns {
            if let Some(i) = self.index.remove(f.as_ref()) {
                victims.push(i);
            }
        }
        if victims.is_empty() {
            return;
        }
        let mut i = 0;
        self.events.retain(|_| {
            let keep = !victims.contains(&i);
            i += 1;
            keep
        });
        self.reindex();
    }

    /// Nombre d'événements.
    #[must_use]
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// `Empty`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// `Clear`.
    pub fn clear(&mut self) {
        self.events.clear();
        self.index.clear();
    }

    /// Les événements dans l'ordre (`Range`).
    pub fn iter(&self) -> std::slice::Iter<'_, RowEvent> {
        self.events.iter()
    }

    /// `Get` : l'événement de la ligne `id`.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&RowEvent> {
        self.index.get(id).and_then(|&i| self.events.get(i))
    }

    /// `FindIndex`.
    #[must_use]
    pub fn find_index(&self, id: &str) -> Option<usize> {
        self.index.get(id).copied()
    }

    /// `Sort` : trie sur la colonne `sort_col`. Le tri par âge (`is_age`) n'utilise les horodatages
    /// des lignes que si toutes en ont un ; sinon la cellule est triée comme une durée, un nombre,
    /// une capacité ou une chaîne (ordre naturel). Égalité départagée par identifiant.
    ///
    /// Le tri Go (`sort.Sort`) n'est pas stable, celui-ci l'est ; l'ordre ne diffère qu'entre lignes
    /// de même identifiant, ce qui n'arrive pas.
    #[expect(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "signature de RowEvents.Sort"
    )]
    pub fn sort(
        &mut self,
        _ns: &str,
        sort_col: usize,
        is_duration: bool,
        is_number: bool,
        is_capacity: bool,
        is_age: bool,
        asc: bool,
    ) {
        let is_age = is_age && self.events.iter().all(|e| e.row.age.is_some());
        let lt = |a: &Row, b: &Row| {
            let l = less_row(is_age, is_number, is_duration, is_capacity, sort_col, a, b);
            if asc { l } else { !l }
        };
        self.events.sort_by(|a, b| {
            if lt(&a.row, &b.row) {
                Ordering::Less
            } else if lt(&b.row, &a.row) {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        });
        self.reindex();
    }
}

impl<'a> IntoIterator for &'a RowEvents {
    type Item = &'a RowEvent;
    type IntoIter = std::slice::Iter<'a, RowEvent>;

    fn into_iter(self) -> Self::IntoIter {
        self.events.iter()
    }
}
