//! Le contrat des vues empilées (`model.Component` : `Primitive`, `Igniter`, `Hinter`,
//! `Filterer`).
//!
//! Les vues futures (navigateur, YAML, logs…) implémentent [`View`]. Une vue ne touche pas à
//! l'application : elle renvoie des [`Effect`] que `update` applique (pile, flash) ou fait
//! remonter à la boucle (`Cmd`).

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::action::MenuHint;
use crate::app::Cmd;
use crate::flash::FlashLevel;
use crate::key::Key;
use crate::theme::Theme;

/// Une vue de la pile.
pub trait View {
    /// `Name` : nom court, affiché dans le fil d'Ariane (`pods`, `yaml`…).
    fn name(&self) -> &str;

    /// Titre du cadre de la vue. Par défaut, le nom.
    fn title(&self) -> String {
        self.name().to_owned()
    }

    /// `Hints` : raccourcis affichés dans le menu, en général `KeyActions::hints`.
    fn hints(&self) -> Vec<MenuHint>;

    /// Dessine la vue dans `area`. Le rendu ne modifie pas la vue (`view` est pur) : un état de
    /// défilement qui dépend de la hauteur se garde dans une `Cell`, ou se calcule ici.
    fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme);

    /// Traite une touche que ni l'application ni la barre de commande n'ont prise.
    fn handle_key(&mut self, key: Key) -> KeyOutcome;

    /// La vue accepte un filtre `/`.
    fn filterable(&self) -> bool {
        false
    }

    /// Le texte du filtre `/` a changé (appelé à chaque frappe, vide à l'effacement).
    fn set_filter(&mut self, _filter: &str) {}

    /// `Start` : la vue passe au sommet de la pile.
    fn start(&mut self) {}

    /// `Stop` : la vue quitte le sommet de la pile.
    fn stop(&mut self) {}

    /// Le temps passe (`Msg::Tick`, toutes les 250 ms) : seule la vue du sommet le reçoit. Le
    /// navigateur y relit ses données au rythme du rafraîchissement (`model.Table.updater`).
    fn tick(&mut self, _now: Instant) -> Vec<Effect> {
        Vec::new()
    }

    /// La vue occupe tout l'écran, sans en-tête ni fil d'Ariane (`SetFullScreen` des logs).
    fn full_screen(&self) -> bool {
        false
    }

    /// `GetSelectedItems` : les objets marqués, sinon celui du curseur.
    fn selected_items(&self) -> Vec<String> {
        Vec::new()
    }

    /// `DeleteMark` : des objets supprimés perdent leur marque.
    fn delete_marks(&mut self, _paths: &[String]) {}

    /// La vue prend toutes les touches, avant les raccourcis de l'application (`:`, `?`,
    /// Ctrl-C…) : le panneau terminal d'une visionneuse externe (ADR-039).
    fn captures_input(&self) -> bool {
        false
    }
}

/// Une boîte de dialogue modale (`Pages.AddPage` d'un `ModalForm`) : tant qu'elle est ouverte,
/// elle prend toutes les touches sauf celles de l'application qui quittent.
pub trait Dialog {
    /// Dessine la boîte par-dessus la vue, dans `area` (la zone des vues).
    fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme);

    /// Traite une touche ; `Some` ferme la boîte et applique ses effets.
    fn handle_key(&mut self, key: Key) -> Option<Vec<Effect>>;

    /// Titre du cadre (`<Delete>`, `<error>`…).
    fn title(&self) -> &str {
        ""
    }

    /// Texte affiché au-dessus du formulaire.
    fn message(&self) -> &str {
        ""
    }
}

/// Réponse d'une vue à une touche.
pub enum KeyOutcome {
    /// Touche non traitée.
    Ignored,
    /// Touche traitée, avec ses effets (éventuellement aucun).
    Handled(Vec<Effect>),
}

impl KeyOutcome {
    /// Touche traitée sans effet.
    #[must_use]
    pub const fn handled() -> Self {
        Self::Handled(Vec::new())
    }
}

/// Effet demandé par une vue.
pub enum Effect {
    /// Empile une vue (`inject`).
    Push(Box<dyn View>),
    /// Dépile la vue du sommet, jamais la dernière (`PrevCmd`).
    Pop,
    /// Affiche un flash.
    Flash(FlashLevel, String),
    /// Change l'état du logo (`App.Status`), effacé par un `ClearStatus`.
    Status(FlashLevel, String),
    /// Commande pour la boucle (rendre la main, quitter…).
    Cmd(Cmd),
    /// Ouvre une boîte de dialogue.
    Dialog(Box<dyn Dialog>),
}

impl std::fmt::Debug for Effect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Push(v) => f.debug_tuple("Push").field(&v.name()).finish(),
            Self::Pop => f.write_str("Pop"),
            Self::Flash(l, m) => f.debug_tuple("Flash").field(l).field(m).finish(),
            Self::Status(l, m) => f.debug_tuple("Status").field(l).field(m).finish(),
            Self::Cmd(c) => f.debug_tuple("Cmd").field(c).finish(),
            Self::Dialog(_) => f.write_str("Dialog"),
        }
    }
}
