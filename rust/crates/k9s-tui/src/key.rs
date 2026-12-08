//! Touches du clavier (`internal/ui/key.go`, `tcell.KeyNames`, `ui.AsKey`).
//!
//! En Go, une touche est un `tcell.Key` : un entier où les caractères valent leur code (`a` = 97,
//! `A` = 65 = `KeyShiftA`), Ctrl-A..Ctrl-Z valent 1..26 et les touches spéciales partent de 256.
//! [`Key`] garde la même partition et le même ordre ([`Key::code`]), et les mêmes noms
//! ([`Key::name`]) : ce sont eux qui s'affichent dans le menu et qui s'écrivent dans
//! `hotkeys.yaml` et `plugins.yaml` (`asKey`).

use std::fmt;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// Une touche, normalisée comme `ui.AsKey` le fait d'un `tcell.EventKey`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    /// Caractère imprimable, majuscule comprise (Shift est porté par le caractère).
    Char(char),
    /// Ctrl + lettre minuscule, ou `' '`, `'\\'`, `']'`, `'^'`, `'_'`.
    Ctrl(char),
    /// Alt + caractère.
    Alt(char),
    /// Entrée.
    Enter,
    /// Tabulation.
    Tab,
    /// Shift-Tab.
    BackTab,
    /// Échap.
    Esc,
    /// Retour arrière (0x7F, `KeyBackspace2` de tcell : ce qu'envoient les terminaux).
    Backspace,
    /// Suppr.
    Delete,
    /// Inser.
    Insert,
    /// Flèche haut.
    Up,
    /// Flèche bas.
    Down,
    /// Flèche gauche.
    Left,
    /// Flèche droite.
    Right,
    /// Shift + flèche gauche (tcell : `KeyLeft` avec `ModShift`, sans nom ni action).
    ShiftLeft,
    /// Shift + flèche droite.
    ShiftRight,
    /// Début.
    Home,
    /// Fin.
    End,
    /// Page précédente.
    PgUp,
    /// Page suivante.
    PgDn,
    /// Touche de fonction F1..F64.
    F(u8),
}

/// Chiffres shiftés d'un clavier QWERTY, dans l'ordre 0..9 (`KeyShift0`..`KeyShift9`).
const SHIFT_DIGITS: [char; 10] = [')', '!', '@', '#', '$', '%', '^', '&', '*', '('];

/// Base des touches spéciales de tcell (`KeyRune`).
const KEY_RUNE: u32 = 256;

impl Key {
    /// La valeur `tcell.Key` équivalente : ordre des touches dans `KeyActions.Hints`.
    #[must_use]
    pub fn code(self) -> u32 {
        match self {
            Self::Char(c) => u32::from(c),
            Self::Ctrl(c) => match c {
                ' ' => 0,
                'a'..='z' => u32::from(c) - u32::from('a') + 1,
                '\\' => 28,
                ']' => 29,
                '^' => 30,
                '_' => 31,
                _ => u32::from(c),
            },
            // `tcell.Key(int16(rune) * int16(ModAlt))` : ModAlt vaut 4.
            Self::Alt(c) => u32::from(c) * 4,
            Self::Tab => 9,
            Self::Enter => 13,
            Self::Esc => 27,
            Self::Backspace => 127,
            Self::Up => KEY_RUNE + 1,
            Self::Down => KEY_RUNE + 2,
            Self::Right | Self::ShiftRight => KEY_RUNE + 3,
            Self::Left | Self::ShiftLeft => KEY_RUNE + 4,
            Self::PgUp => KEY_RUNE + 10,
            Self::PgDn => KEY_RUNE + 11,
            Self::Home => KEY_RUNE + 12,
            Self::End => KEY_RUNE + 13,
            Self::Insert => KEY_RUNE + 14,
            Self::Delete => KEY_RUNE + 15,
            Self::BackTab => KEY_RUNE + 22,
            Self::F(n) => KEY_RUNE + 22 + u32::from(n),
        }
    }

    /// Le nom de la touche (`tcell.KeyNames` complété par `initKeys` de k9s), ou `None` si
    /// tcell n'en a pas : une telle touche n'apparaît pas dans le menu.
    #[must_use]
    pub fn name(self) -> Option<String> {
        let s = match self {
            Self::Char(c) => return char_name(c),
            Self::Ctrl(c) => return ctrl_name(c),
            Self::Alt(_) | Self::ShiftLeft | Self::ShiftRight => return None,
            Self::F(n) if (1..=64).contains(&n) => return Some(format!("F{n}")),
            Self::F(_) => return None,
            Self::Enter => "Enter",
            Self::Tab => "Tab",
            Self::BackTab => "Backtab",
            Self::Esc => "Esc",
            Self::Backspace => "Backspace2",
            Self::Delete => "Delete",
            Self::Insert => "Insert",
            Self::Up => "Up",
            Self::Down => "Down",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Home => "Home",
            Self::End => "End",
            Self::PgUp => "PgUp",
            Self::PgDn => "PgDn",
        };
        Some(s.to_owned())
    }

    /// `asKey` : la touche qui porte ce nom (sensible à la casse), comme dans `hotkeys.yaml`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        let special = match name {
            "Enter" => Some(Self::Enter),
            "Tab" => Some(Self::Tab),
            "Backtab" => Some(Self::BackTab),
            "Esc" => Some(Self::Esc),
            "Backspace" => Some(Self::Ctrl('h')),
            "Backspace2" => Some(Self::Backspace),
            "Delete" => Some(Self::Delete),
            "Insert" => Some(Self::Insert),
            "Up" => Some(Self::Up),
            "Down" => Some(Self::Down),
            "Left" => Some(Self::Left),
            "Right" => Some(Self::Right),
            "Home" => Some(Self::Home),
            "End" => Some(Self::End),
            "PgUp" => Some(Self::PgUp),
            "PgDn" => Some(Self::PgDn),
            "space" => Some(Self::Char(' ')),
            "Ctrl-Space" => Some(Self::Ctrl(' ')),
            _ => None,
        };
        if special.is_some() {
            return special;
        }
        if let Some(n) = name.strip_prefix('F') {
            // Le nom recalculé élimine « F01 », « F+1 » et « F65 ».
            let k = n.parse::<u8>().ok().map(Self::F)?;
            return (k.name().as_deref() == Some(name)).then_some(k);
        }
        if let Some(rest) = name.strip_prefix("Ctrl-") {
            let mut cc = rest.chars();
            let (Some(c), None) = (cc.next(), cc.next()) else {
                return None;
            };
            let k = Self::Ctrl(c.to_ascii_lowercase());
            return (c.is_ascii_uppercase() || "\\]^_".contains(c))
                .then_some(k)
                .filter(|k| k.name().as_deref() == Some(name));
        }
        if let Some(rest) = name.strip_prefix("Shift-") {
            let mut cc = rest.chars();
            let (Some(c), None) = (cc.next(), cc.next()) else {
                return None;
            };
            return match c {
                'A'..='Z' => Some(Self::Char(c)),
                '0'..='9' => Some(Self::Char(SHIFT_DIGITS[digit(c)])),
                _ => None,
            };
        }
        let mut cc = name.chars();
        match (cc.next(), cc.next()) {
            (Some(c @ ('a'..='z' | '0'..='9' | '?' | '/')), None) => Some(Self::Char(c)),
            _ => None,
        }
    }

    /// `ui.AsKey` sur un événement crossterm. Seuls les appuis (et répétitions) comptent ;
    /// les relâchements (protocole kitty) donnent `None`.
    #[must_use]
    pub fn from_event(ev: KeyEvent) -> Option<Self> {
        if ev.kind == KeyEventKind::Release {
            return None;
        }
        let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
        let alt = ev.modifiers.contains(KeyModifiers::ALT);
        let k = match ev.code {
            KeyCode::Char(c) if ctrl => match c.to_ascii_lowercase() {
                // Mêmes codes que Tab, Entrée et Échap chez tcell.
                'i' => Self::Tab,
                'm' => Self::Enter,
                '[' => Self::Esc,
                c @ ('a'..='z' | ' ' | '\\' | ']' | '^' | '_') => Self::Ctrl(c),
                _ => return None,
            },
            KeyCode::Char(c) if alt => Self::Alt(c),
            KeyCode::Char(c) => Self::Char(c),
            KeyCode::Enter => Self::Enter,
            KeyCode::Tab if ev.modifiers.contains(KeyModifiers::SHIFT) => Self::BackTab,
            KeyCode::Tab => Self::Tab,
            KeyCode::BackTab => Self::BackTab,
            KeyCode::Esc => Self::Esc,
            KeyCode::Backspace => Self::Backspace,
            KeyCode::Delete => Self::Delete,
            KeyCode::Insert => Self::Insert,
            KeyCode::Up => Self::Up,
            KeyCode::Down => Self::Down,
            KeyCode::Left if ev.modifiers.contains(KeyModifiers::SHIFT) => Self::ShiftLeft,
            KeyCode::Right if ev.modifiers.contains(KeyModifiers::SHIFT) => Self::ShiftRight,
            KeyCode::Left => Self::Left,
            KeyCode::Right => Self::Right,
            KeyCode::Home => Self::Home,
            KeyCode::End => Self::End,
            KeyCode::PageUp => Self::PgUp,
            KeyCode::PageDown => Self::PgDn,
            KeyCode::F(n) => Self::F(n),
            _ => return None,
        };
        Some(k)
    }
}

fn digit(c: char) -> usize {
    (u32::from(c) - u32::from('0')) as usize
}

fn char_name(c: char) -> Option<String> {
    match c {
        'a'..='z' | '0'..='9' | '?' | '/' => Some(c.to_string()),
        ' ' => Some("space".into()),
        'A'..='Z' => Some(format!("Shift-{c}")),
        _ => SHIFT_DIGITS
            .iter()
            .position(|&d| d == c)
            .map(|i| format!("Shift-{i}")),
    }
}

fn ctrl_name(c: char) -> Option<String> {
    let s = match c {
        // Ctrl-H a le code de Backspace chez tcell (Ctrl-I et Ctrl-M sont normalisés en Tab et
        // Entrée par `from_event`).
        'h' => "Backspace".to_owned(),
        'i' | 'm' => return None,
        'a'..='z' => format!("Ctrl-{}", c.to_ascii_uppercase()),
        ' ' => "Ctrl-Space".to_owned(),
        '\\' | ']' | '^' | '_' => format!("Ctrl-{c}"),
        _ => return None,
    };
    Some(s)
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(n) => f.write_str(&n),
            None => write!(f, "{self:?}"),
        }
    }
}

impl From<char> for Key {
    fn from(c: char) -> Self {
        Self::Char(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noms_comme_tcell() {
        assert_eq!(Key::Char('a').name().as_deref(), Some("a"));
        assert_eq!(Key::Char('7').name().as_deref(), Some("7"));
        assert_eq!(Key::Char('D').name().as_deref(), Some("Shift-D"));
        assert_eq!(Key::Char('!').name().as_deref(), Some("Shift-1"));
        assert_eq!(Key::Char(')').name().as_deref(), Some("Shift-0"));
        assert_eq!(Key::Char(' ').name().as_deref(), Some("space"));
        assert_eq!(Key::Char('?').name().as_deref(), Some("?"));
        assert_eq!(Key::Char(':').name(), None);
        assert_eq!(Key::Ctrl('d').name().as_deref(), Some("Ctrl-D"));
        assert_eq!(Key::Ctrl('h').name().as_deref(), Some("Backspace"));
        assert_eq!(Key::Backspace.name().as_deref(), Some("Backspace2"));
        assert_eq!(Key::F(12).name().as_deref(), Some("F12"));
        assert_eq!(Key::Esc.name().as_deref(), Some("Esc"));
    }

    #[test]
    fn nom_aller_retour() {
        let mut keys: Vec<Key> = ('a'..='z')
            .chain('A'..='Z')
            .chain('0'..='9')
            .chain(SHIFT_DIGITS)
            .chain([' ', '?', '/'])
            .map(Key::Char)
            .collect();
        keys.extend(('a'..='z').filter(|c| !"im".contains(*c)).map(Key::Ctrl));
        keys.extend([' ', '\\', ']', '^', '_'].map(Key::Ctrl));
        keys.extend((1..=64).map(Key::F));
        keys.extend([
            Key::Enter,
            Key::Tab,
            Key::BackTab,
            Key::Esc,
            Key::Backspace,
            Key::Delete,
            Key::Insert,
            Key::Up,
            Key::Down,
            Key::Left,
            Key::Right,
            Key::Home,
            Key::End,
            Key::PgUp,
            Key::PgDn,
        ]);
        for k in keys {
            let n = k.name().unwrap_or_else(|| panic!("{k:?} sans nom"));
            assert_eq!(Key::from_name(&n), Some(k), "{n}");
        }
        for bad in [
            "", "ctrl-a", "Ctrl-", "Ctrl-AB", "F0", "F65", "F01", "Shift-a", "A", ":",
        ] {
            assert_eq!(Key::from_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn codes_tcell() {
        assert_eq!(Key::Ctrl('a').code(), 1);
        assert_eq!(Key::Ctrl('z').code(), 26);
        assert_eq!(Key::Char('a').code(), 97);
        assert_eq!(Key::Char('A').code(), 65);
        assert_eq!(Key::Enter.code(), 13);
        assert_eq!(Key::Backspace.code(), 127);
        assert_eq!(Key::Up.code(), 257);
        assert_eq!(Key::Delete.code(), 271);
        assert_eq!(Key::F(1).code(), 279);
    }

    #[test]
    fn depuis_crossterm() {
        let ev = |code, m| KeyEvent::new(code, m);
        assert_eq!(
            Key::from_event(ev(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(Key::Ctrl('c'))
        );
        assert_eq!(
            Key::from_event(ev(KeyCode::Char('A'), KeyModifiers::SHIFT)),
            Some(Key::Char('A'))
        );
        assert_eq!(
            Key::from_event(ev(KeyCode::Char('x'), KeyModifiers::ALT)),
            Some(Key::Alt('x'))
        );
        assert_eq!(
            Key::from_event(ev(KeyCode::Char('m'), KeyModifiers::CONTROL)),
            Some(Key::Enter)
        );
        let mut rel = ev(KeyCode::Char('q'), KeyModifiers::NONE);
        rel.kind = KeyEventKind::Release;
        assert_eq!(Key::from_event(rel), None);
    }
}
