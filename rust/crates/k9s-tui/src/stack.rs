//! Pile des vues (`internal/model/stack.go`, `ui/pages.go`, `view/page_stack.go`).
//!
//! En Go, la pile prévient des écouteurs (pages, menu, crumbs). Ici le menu et le fil d'Ariane
//! sont recalculés depuis la pile à chaque rendu : rien à synchroniser.

use crate::view::View;

/// Pile des vues ; seule celle du sommet est affichée et reçoit les touches.
#[derive(Default)]
pub struct Stack {
    views: Vec<Box<dyn View>>,
}

impl std::fmt::Debug for Stack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.views.iter().map(|v| v.name()))
            .finish()
    }
}

impl Stack {
    /// Pile vide.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `Push` : arrête le sommet actuel, empile et démarre la nouvelle vue.
    pub fn push(&mut self, mut v: Box<dyn View>) {
        if let Some(top) = self.views.last_mut() {
            top.stop();
        }
        v.start();
        self.views.push(v);
    }

    /// `Pop` : arrête et retire le sommet, redémarre le nouveau sommet.
    pub fn pop(&mut self) -> Option<Box<dyn View>> {
        let mut v = self.views.pop()?;
        v.stop();
        if let Some(top) = self.views.last_mut() {
            top.start();
        }
        Some(v)
    }

    /// `Clear` : dépile tout.
    pub fn clear(&mut self) {
        while self.pop().is_some() {}
    }

    /// `Top`.
    #[must_use]
    pub fn top(&self) -> Option<&dyn View> {
        self.views.last().map(AsRef::as_ref)
    }

    /// Le sommet, modifiable.
    pub fn top_mut(&mut self) -> Option<&mut (dyn View + 'static)> {
        self.views.last_mut().map(AsMut::as_mut)
    }

    /// `Previous` : la vue sous le sommet (le sommet s'il est seul).
    #[must_use]
    pub fn previous(&self) -> Option<&dyn View> {
        let n = self.views.len();
        self.views.get(n.saturating_sub(2)).map(AsRef::as_ref)
    }

    /// `Empty`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.views.is_empty()
    }

    /// `IsLast` : une seule vue.
    #[must_use]
    pub fn is_last(&self) -> bool {
        self.views.len() == 1
    }

    /// Nombre de vues.
    #[must_use]
    pub fn len(&self) -> usize {
        self.views.len()
    }

    /// `Flatten` : les noms, de la base au sommet (le fil d'Ariane).
    #[must_use]
    pub fn crumbs(&self) -> Vec<&str> {
        self.views.iter().map(|v| v.name()).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    use super::*;
    use crate::action::MenuHint;
    use crate::key::Key;
    use crate::theme::Theme;
    use crate::view::KeyOutcome;

    struct Probe {
        name: &'static str,
        log: Rc<RefCell<Vec<String>>>,
    }

    impl View for Probe {
        fn name(&self) -> &str {
            self.name
        }
        fn hints(&self) -> Vec<MenuHint> {
            Vec::new()
        }
        fn render(&self, _: Rect, _: &mut Buffer, _: &Theme) {}
        fn handle_key(&mut self, _: Key) -> KeyOutcome {
            KeyOutcome::Ignored
        }
        fn start(&mut self) {
            self.log.borrow_mut().push(format!("start {}", self.name));
        }
        fn stop(&mut self) {
            self.log.borrow_mut().push(format!("stop {}", self.name));
        }
    }

    #[test]
    fn cycle_de_vie_et_crumbs() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let probe = |name| {
            Box::new(Probe {
                name,
                log: log.clone(),
            })
        };
        let mut s = Stack::new();
        assert!(s.top().is_none());
        assert!(s.previous().is_none());
        s.push(probe("pods"));
        assert!(s.is_last());
        assert_eq!(s.previous().map(View::name), Some("pods"));
        s.push(probe("yaml"));
        assert_eq!(s.crumbs(), ["pods", "yaml"]);
        assert_eq!(s.previous().map(View::name), Some("pods"));
        assert_eq!(
            s.pop().map(|v| v.name().to_owned()).as_deref(),
            Some("yaml")
        );
        assert_eq!(s.top().map(View::name), Some("pods"));
        s.push(probe("logs"));
        s.clear();
        assert!(s.is_empty());
        assert_eq!(
            *log.borrow(),
            [
                "start pods",
                "stop pods",
                "start yaml",
                "stop yaml",
                "start pods",
                "stop pods",
                "start logs",
                "stop logs",
                "start pods",
                "stop pods",
            ]
        );
    }
}
