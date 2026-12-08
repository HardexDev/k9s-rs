//! La vue d'aide (`internal/view/help.go`) : raccourcis de la vue courante, puis généraux et de
//! navigation, en colonnes.
//!
//! Non porté : la section `HOTKEYS` (`hotkeys.yaml`, phase 3) et les raccourcis « extra » d'une
//! vue (`ExtraHints`, aucune vue portée n'en a).

use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Widget};

use crate::action::{KeyAction, KeyActions, MenuHint, atoi, sort_hints};
use crate::app::HELP_NAME;
use crate::key::Key;
use crate::theme::{Theme, color, named};
use crate::view::{Effect, KeyOutcome, View};

/// `helpTitle`.
const HELP_TITLE: &str = "Help";

/// `showGeneral`.
const GENERAL: [(&str, &str); 19] = [
    ("?", "Help"),
    ("Ctrl-a", "Aliases"),
    (":cmd", "Command mode"),
    ("/term", "Filter mode"),
    ("esc", "Back/Clear"),
    ("q", "Back"),
    ("tab", "Field Next"),
    ("backtab", "Field Previous"),
    ("Ctrl-r", "Reload"),
    ("Ctrl-u", "Command Clear"),
    ("Ctrl-e", "Toggle Header"),
    ("Ctrl-g", "Toggle Crumbs"),
    (":q", "Quit"),
    ("space", "Mark"),
    ("Ctrl-space", "Mark Range"),
    ("Ctrl-\\", "Mark Clear"),
    ("Ctrl-s", "Save"),
    ("shift-left", "Select Previous Column"),
    ("shift-right", "Select Next Column"),
];

/// `showNav`.
const NAVIGATION: [(&str, &str); 11] = [
    ("g", "Goto Top"),
    ("Shift-g", "Goto Bottom"),
    ("Ctrl-b", "Page Up"),
    ("Ctrl-f", "Page Down"),
    ("h", "Left"),
    ("l", "Right"),
    ("k", "Up"),
    ("j", "Down"),
    ("[", "History Back"),
    ("]", "History Forward"),
    ("-", "Last Used Command"),
];

fn hints(src: &[(&str, &str)]) -> Vec<MenuHint> {
    src.iter().map(|(k, d)| MenuHint::new(*k, *d)).collect()
}

/// `ToMnemonic` : `<touche>` en minuscules.
#[must_use]
pub fn to_mnemonic(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    format!("<{}>", s.to_lowercase())
}

/// La vue d'aide.
#[derive(Debug, Clone)]
pub struct Help {
    sections: Vec<(&'static str, Vec<MenuHint>)>,
    actions: KeyActions<()>,
}

impl Help {
    /// L'aide de la vue dont voici les raccourcis (`Top().Hints`), tous, visibles ou non.
    #[must_use]
    pub fn new(mut resource: Vec<MenuHint>) -> Self {
        sort_hints(&mut resource);
        let mut general = hints(&GENERAL);
        sort_hints(&mut general);
        let mut nav = hints(&NAVIGATION);
        sort_hints(&mut nav);
        let actions = [
            (Key::Esc, KeyAction::new("Back", (), true)),
            (Key::Char('q'), KeyAction::new("Back", (), false)),
            (Key::Char('?'), KeyAction::new("Back", (), false)),
            (Key::Enter, KeyAction::new("Back", (), false)),
        ]
        .into_iter()
        .collect();
        Self {
            sections: vec![
                ("RESOURCE", resource),
                ("GENERAL", general),
                ("NAVIGATION", nav),
            ],
            actions,
        }
    }

    /// Les sections : titre et raccourcis triés.
    #[must_use]
    pub fn sections(&self) -> &[(&'static str, Vec<MenuHint>)] {
        &self.sections
    }
}

impl View for Help {
    fn name(&self) -> &str {
        HELP_NAME
    }

    fn hints(&self) -> Vec<MenuHint> {
        self.actions.hints()
    }

    fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let h = &theme.styles.k9s.help;
        let bg = Style::new().bg(color(&h.bg_color));
        let block = Block::bordered()
            .border_style(Style::new().fg(color(&theme.styles.k9s.frame.border.focus_color)))
            .title(Line::styled(
                format!(" {HELP_TITLE} "),
                Style::new().fg(named("aqua")).add_modifier(Modifier::BOLD),
            ))
            .title_alignment(Alignment::Center)
            .style(bg);
        let inner = crate::widgets::pad_x(block.inner(area));
        block.render(area, buf);
        let key = bg.fg(color(&h.key_color)).add_modifier(Modifier::BOLD);
        let num_key = bg.fg(color(&h.num_key_color)).add_modifier(Modifier::BOLD);
        let info = bg.fg(color(&h.fg_color));
        let heading = bg.fg(color(&h.section_color)).add_modifier(Modifier::BOLD);
        let mut x = inner.x;
        for (title, hh) in &self.sections {
            if x >= inner.right() {
                break;
            }
            let max_key = hh.iter().map(|h| h.mnemonic.len()).max().unwrap_or(0) + 2;
            let max_desc = hh.iter().map(|h| h.description.len()).max().unwrap_or(0);
            let w = inner.right() - x;
            buf.set_line(x, inner.y, &Line::from(Span::styled(*title, heading)), w);
            for (i, hint) in hh.iter().enumerate() {
                let y = inner.y + 1 + u16::try_from(i).unwrap_or(u16::MAX);
                if y >= inner.bottom() {
                    break;
                }
                let ks = if atoi(&hint.mnemonic).is_some() {
                    num_key
                } else {
                    key
                };
                let line = Line::from(vec![
                    Span::styled(format!("{:<max_key$} ", to_mnemonic(&hint.mnemonic)), ks),
                    Span::styled(hint.description.clone(), info),
                ]);
                buf.set_line(x, y, &line, w);
            }
            let step = u16::try_from(max_key + 1 + max_desc + 3).unwrap_or(u16::MAX);
            x = x.saturating_add(step);
        }
    }

    fn handle_key(&mut self, key: Key) -> KeyOutcome {
        if self.actions.get(key).is_some() {
            return KeyOutcome::Handled(vec![Effect::Pop]);
        }
        KeyOutcome::Ignored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_triees() {
        let h = Help::new(vec![MenuHint::new("y", "YAML"), MenuHint::new("0", "all")]);
        let s = h.sections();
        assert_eq!(s[0].0, "RESOURCE");
        assert_eq!(s[0].1[0].mnemonic, "0");
        assert_eq!(s[1].1.len(), GENERAL.len());
        assert_eq!(to_mnemonic("Ctrl-A"), "<ctrl-a>");
        let visible = h.hints().iter().filter(|h| h.visible).count();
        assert_eq!(visible, 1, "seul Esc est visible dans le menu");
    }
}
