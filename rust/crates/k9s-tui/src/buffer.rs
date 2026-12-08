//! Tampon de la barre `:` ou `/` (`internal/model/cmd_buff.go`, `fish_buff.go`) et ses touches
//! (`internal/ui/prompt.go`, `keyboard`).
//!
//! En Go, `FishBuff` enrobe `CmdBuff` et notifie des écouteurs. Ici, un seul type : le tampon est
//! une valeur, et c'est l'appelant (`AppState`) qui recalcule les suggestions quand
//! [`handle_key`] répond [`PromptEvent::Typed`].

use crate::key::Key;

/// Nature du tampon (`model.BufferKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BufferKind {
    /// Barre `:`.
    Command,
    /// Barre `/`.
    Filter,
}

/// Texte saisi, suggestion courante et liste des suggestions (`model.FishBuff`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdBuff {
    kind: BufferKind,
    active: bool,
    text: String,
    suggestion: String,
    suggestions: Vec<String>,
    index: Option<usize>,
}

impl CmdBuff {
    /// `NewFishBuff`.
    #[must_use]
    pub const fn new(kind: BufferKind) -> Self {
        Self {
            kind,
            active: false,
            text: String::new(),
            suggestion: String::new(),
            suggestions: Vec::new(),
            index: None,
        }
    }

    /// `GetKind`.
    #[must_use]
    pub const fn kind(&self) -> BufferKind {
        self.kind
    }

    /// `IsActive`.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// `SetActive`.
    pub const fn set_active(&mut self, b: bool) {
        self.active = b;
    }

    /// `InCmdMode` : actif et non vide.
    #[must_use]
    pub const fn in_cmd_mode(&self) -> bool {
        self.active && !self.text.is_empty()
    }

    /// `GetText`.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// `GetSuggestion` : la fin proposée, affichée après le texte.
    #[must_use]
    pub fn suggestion(&self) -> &str {
        &self.suggestion
    }

    /// `Empty`.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// `SetText` : remplace (`wipe`) ou complète le texte, et fixe la suggestion.
    pub fn set_text(&mut self, text: &str, suggestion: &str, wipe: bool) {
        if wipe {
            self.text.clear();
        }
        self.text.push_str(text);
        suggestion.clone_into(&mut self.suggestion);
    }

    /// `Add` (sans le recalcul des suggestions, fait par l'appelant).
    pub fn add(&mut self, c: char) {
        self.text.push(c);
    }

    /// `Delete` : retire le dernier caractère et efface la suggestion. Renvoie `false` si le
    /// tampon était vide.
    pub fn delete(&mut self) -> bool {
        if self.text.pop().is_none() {
            return false;
        }
        self.suggestion.clear();
        true
    }

    /// `ClearText`.
    pub fn clear_text(&mut self) {
        self.text.clear();
        self.suggestion.clear();
    }

    /// `Reset` : vide et désactive.
    pub fn reset(&mut self) {
        self.clear_text();
        self.active = false;
    }

    /// `fireSuggestionChanged` : nouvelle liste, la première devient la suggestion courante.
    pub fn set_suggestions(&mut self, ss: Vec<String>) {
        self.index = (!ss.is_empty()).then_some(0);
        self.suggestion = ss.first().cloned().unwrap_or_default();
        self.suggestions = ss;
    }

    /// Les suggestions en cours.
    #[must_use]
    pub fn suggestions(&self) -> &[String] {
        &self.suggestions
    }

    /// `NextSuggestion` : suivante, en boucle.
    pub fn next_suggestion(&mut self) -> Option<String> {
        let n = self.suggestions.len();
        if n == 0 {
            return None;
        }
        let i = self.index.map_or(0, |i| if i + 1 >= n { 0 } else { i + 1 });
        self.index = Some(i);
        Some(self.suggestions[i].clone())
    }

    /// `PrevSuggestion` : précédente, en boucle.
    pub fn prev_suggestion(&mut self) -> Option<String> {
        let n = self.suggestions.len();
        if n == 0 {
            return None;
        }
        let i = match self.index {
            None => 0,
            Some(0) => n - 1,
            Some(i) => i - 1,
        };
        self.index = Some(i);
        Some(self.suggestions[i].clone())
    }

    /// `CurrentSuggestion`.
    #[must_use]
    pub fn current_suggestion(&self) -> Option<&str> {
        self.index
            .and_then(|i| self.suggestions.get(i))
            .map(String::as_str)
    }

    /// `ClearSuggestions`.
    pub fn clear_suggestions(&mut self) {
        self.suggestions.clear();
        self.index = None;
    }
}

/// Effet d'une touche sur le tampon actif.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptEvent {
    /// Caractère ajouté ou retiré : l'appelant recalcule les suggestions (`Notify`).
    Typed,
    /// Texte ou suggestion changé sans recalcul (effacement, complétion, Haut/Bas).
    Edited,
    /// Entrée : texte validé, tampon désactivé.
    Accepted,
    /// Échap : texte effacé, tampon désactivé.
    Cancelled,
    /// Touche avalée sans effet : la barre a le focus et garde toutes les touches.
    Consumed,
}

/// `Prompt.keyboard` : applique une touche au tampon actif.
pub fn handle_key(b: &mut CmdBuff, key: Key) -> PromptEvent {
    match key {
        Key::Backspace | Key::Ctrl('h') | Key::Delete => {
            if b.delete() {
                PromptEvent::Typed
            } else {
                PromptEvent::Consumed
            }
        }
        Key::Char(c) if is_valid_input_rune(c) => {
            b.add(c);
            PromptEvent::Typed
        }
        Key::Esc => {
            b.reset();
            PromptEvent::Cancelled
        }
        Key::Enter | Key::Ctrl('e') => {
            b.suggestion.clear();
            b.active = false;
            PromptEvent::Accepted
        }
        Key::Ctrl('w' | 'u') => {
            b.clear_text();
            PromptEvent::Edited
        }
        // Haut donne la suivante et Bas la précédente, comme en Go.
        Key::Up => b.next_suggestion().map_or(PromptEvent::Consumed, |s| {
            b.suggestion = s;
            PromptEvent::Edited
        }),
        Key::Down => b.prev_suggestion().map_or(PromptEvent::Consumed, |s| {
            b.suggestion = s;
            PromptEvent::Edited
        }),
        Key::Tab | Key::Right | Key::Ctrl('f') => match b.current_suggestion() {
            Some(s) => {
                let s = s.to_owned();
                b.text.push_str(&s);
                b.suggestion.clear();
                b.clear_suggestions();
                PromptEvent::Edited
            }
            None => PromptEvent::Consumed,
        },
        _ => PromptEvent::Consumed,
    }
}

/// `isValidInputRune` : refuse les caractères de contrôle (sauf `\t`, `\n`, `\r`) qui viennent
/// des séquences d'échappement du terminal.
///
/// Go demande aussi `unicode.IsPrint` ; Rust n'a pas les catégories Unicode, donc les
/// caractères de format (ZWJ…) et les zones privées passent ici.
#[must_use]
pub fn is_valid_input_rune(c: char) -> bool {
    !c.is_control() || matches!(c, '\t' | '\n' | '\r')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(b: &mut CmdBuff, s: &str) {
        for c in s.chars() {
            assert_eq!(handle_key(b, Key::Char(c)), PromptEvent::Typed);
        }
    }

    #[test]
    fn saisie_effacement() {
        let mut b = CmdBuff::new(BufferKind::Command);
        b.set_active(true);
        assert!(!b.in_cmd_mode());
        typed(&mut b, "pod");
        assert_eq!(b.text(), "pod");
        assert!(b.in_cmd_mode());
        assert_eq!(handle_key(&mut b, Key::Backspace), PromptEvent::Typed);
        assert_eq!(b.text(), "po");
        assert_eq!(handle_key(&mut b, Key::Ctrl('w')), PromptEvent::Edited);
        assert!(b.is_empty());
        assert_eq!(handle_key(&mut b, Key::Backspace), PromptEvent::Consumed);
        assert!(b.is_active());
    }

    #[test]
    fn caracteres_de_controle_refuses() {
        let mut b = CmdBuff::new(BufferKind::Command);
        for c in ['\u{0}', '\u{1}', '\u{1b}', '\u{7f}'] {
            assert_eq!(handle_key(&mut b, Key::Char(c)), PromptEvent::Consumed);
        }
        assert!(b.is_empty());
        for c in ['a', 'É', '日', ' ', '-'] {
            assert!(is_valid_input_rune(c), "{c:?}");
        }
    }

    #[test]
    fn entree_et_echap() {
        let mut b = CmdBuff::new(BufferKind::Filter);
        b.set_active(true);
        typed(&mut b, "ngx");
        b.set_suggestions(vec!["inx".into()]);
        assert_eq!(handle_key(&mut b, Key::Enter), PromptEvent::Accepted);
        assert_eq!(
            (b.text(), b.suggestion(), b.is_active()),
            ("ngx", "", false)
        );

        b.set_active(true);
        assert_eq!(handle_key(&mut b, Key::Esc), PromptEvent::Cancelled);
        assert_eq!((b.text(), b.is_active()), ("", false));
    }

    #[test]
    fn suggestions_en_boucle() {
        let mut b = CmdBuff::new(BufferKind::Command);
        b.set_text("de", "", true);
        b.set_suggestions(vec!["ploy".into(), "fault".into(), "v".into()]);
        assert_eq!(b.suggestion(), "ploy");
        assert_eq!(handle_key(&mut b, Key::Up), PromptEvent::Edited);
        assert_eq!(b.suggestion(), "fault");
        handle_key(&mut b, Key::Up);
        handle_key(&mut b, Key::Up);
        assert_eq!(b.suggestion(), "ploy");
        handle_key(&mut b, Key::Down);
        assert_eq!(b.suggestion(), "v");
        assert_eq!(handle_key(&mut b, Key::Tab), PromptEvent::Edited);
        assert_eq!((b.text(), b.suggestion()), ("dev", ""));
        assert!(b.suggestions().is_empty());
        assert_eq!(handle_key(&mut b, Key::Tab), PromptEvent::Consumed);
    }

    #[test]
    fn suggestions_vides() {
        let mut b = CmdBuff::new(BufferKind::Command);
        b.set_suggestions(Vec::new());
        assert_eq!(b.current_suggestion(), None);
        assert_eq!(b.next_suggestion(), None);
        assert_eq!(b.prev_suggestion(), None);
        assert_eq!(handle_key(&mut b, Key::Down), PromptEvent::Consumed);
    }

    #[test]
    fn effacer_retire_la_suggestion() {
        let mut b = CmdBuff::new(BufferKind::Command);
        b.set_text("pods", "", true);
        b.set_suggestions(vec!["x".into()]);
        assert!(b.delete());
        assert_eq!((b.text(), b.suggestion()), ("pod", ""));
    }
}
