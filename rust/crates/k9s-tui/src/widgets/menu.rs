//! Menu des raccourcis (`internal/ui/menu.go`) : colonnes de 6 lignes, namespaces favoris
//! (raccourcis numériques) dans les premières colonnes.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use crate::action::{MenuHint, atoi, sort_hints};
use crate::theme::{Theme, color, text_modifier};

/// Lignes du menu (`maxRows`).
pub const MAX_ROWS: usize = 6;

/// Le menu de la vue du sommet.
#[derive(Debug, Clone, Copy)]
pub struct Menu<'a> {
    hints: &'a [MenuHint],
    theme: &'a Theme,
}

impl<'a> Menu<'a> {
    /// Menu de ces raccourcis.
    #[must_use]
    pub const fn new(hints: &'a [MenuHint], theme: &'a Theme) -> Self {
        Self { hints, theme }
    }

    /// `HydrateMenu` : le tableau des cellules, ligne par ligne.
    #[must_use]
    pub fn cells(&self) -> Vec<Vec<Line<'static>>> {
        let mut hh = self.hints.to_vec();
        sort_hints(&mut hh);

        let has_digits = hh.iter().any(|h| h.visible && has_digit(&h.mnemonic));
        let col_count = hh.len() / MAX_ROWS + 1 + usize::from(has_digits);
        let mut table = vec![vec![MenuHint::default(); col_count]; MAX_ROWS];
        let mut max_keys = vec![0_usize; col_count];

        // `buildMenuTable` : les raccourcis numériques remplissent les premières colonnes, les
        // autres commencent une nouvelle colonne.
        let (mut row, mut col, mut first_cmd) = (0, 0, true);
        for h in hh.iter().filter(|h| h.visible) {
            if !has_digit(&h.mnemonic) && first_cmd {
                (row, col, first_cmd) = (0, col + 1, false);
                if table[0][0].is_blank() {
                    col = 0;
                }
            }
            // Go sortirait du tableau (panique) ; ici les raccourcis en trop sont ignorés.
            if col >= col_count {
                break;
            }
            max_keys[col] = max_keys[col].max(h.mnemonic.len());
            table[row][col] = h.clone();
            row += 1;
            if row >= MAX_ROWS {
                (row, col) = (0, col + 1);
            }
        }

        table
            .iter()
            .map(|r| {
                r.iter()
                    .zip(&max_keys)
                    .map(|(h, size)| self.format(h, *size))
                    .collect()
            })
            .collect()
    }

    /// `formatMenu`.
    fn format(&self, h: &MenuHint, size: usize) -> Line<'static> {
        if h.mnemonic.is_empty() || h.description.is_empty() {
            return Line::default();
        }
        let menu = &self.theme.styles.k9s.frame.menu;
        let fg = Style::new()
            .fg(color(&menu.fg_color))
            .add_modifier(text_modifier(menu.fg_style.to_short_string()));
        let (key, key_color) = match atoi(&h.mnemonic) {
            // `formatNSMenu`.
            Some(i) => (format!("<{i}> "), &menu.num_key_color),
            // `formatPlainMenu` : touche cadrée sur la plus longue de la colonne.
            None => (
                format!("{:<w$} ", to_mnemonic(&h.mnemonic), w = size + 2),
                &menu.key_color,
            ),
        };
        Line::from(vec![
            Span::raw(" "),
            Span::styled(
                key,
                Style::new()
                    .fg(color(key_color))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("{} ", h.description), fg),
        ])
    }
}

/// `menuRX` : le raccourci contient un chiffre (`F1` et `Shift-1` compris, comme en Go).
fn has_digit(s: &str) -> bool {
    s.bytes().any(|b| b.is_ascii_digit())
}

/// `ToMnemonic` : `<ctrl-d>`.
#[must_use]
pub fn to_mnemonic(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    format!("<{}>", s.to_lowercase())
}

impl Widget for Menu<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let cells = self.cells();
        let cols = cells.first().map_or(0, Vec::len);
        // Une colonne de tview.Table : largeur de sa plus large cellule, un espace entre deux.
        let mut x = area.x;
        for c in 0..cols {
            let right = area.right();
            if x >= right {
                break;
            }
            let width = cells.iter().map(|r| r[c].width()).max().unwrap_or(0);
            for (r, row) in cells.iter().enumerate().take(usize::from(area.height)) {
                let y = area.y + u16::try_from(r).unwrap_or(u16::MAX);
                buf.set_line(x, y, &row[c], right - x);
            }
            x = x
                .saturating_add(u16::try_from(width).unwrap_or(u16::MAX))
                .saturating_add(1);
        }
    }
}
