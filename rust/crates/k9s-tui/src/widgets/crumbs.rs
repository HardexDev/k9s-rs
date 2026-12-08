//! Fil d'Ariane (`internal/ui/crumbs.go`) : une pastille par vue de la pile, la dernière dans
//! la couleur active.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use super::pad_x;
use crate::theme::{Theme, color};

/// Le fil d'Ariane.
#[derive(Debug, Clone, Copy)]
pub struct Crumbs<'a> {
    crumbs: &'a [&'a str],
    theme: &'a Theme,
}

impl<'a> Crumbs<'a> {
    /// Fil de ces noms, de la base au sommet.
    #[must_use]
    pub const fn new(crumbs: &'a [&'a str], theme: &'a Theme) -> Self {
        Self { crumbs, theme }
    }

    /// `refresh` : ` <nom> ` sur fond de pastille, puis un espace sur le fond du corps.
    #[must_use]
    pub fn line(&self) -> Line<'static> {
        let c = &self.theme.styles.k9s.frame.crumb;
        let last = self.crumbs.len().saturating_sub(1);
        let mut spans = Vec::with_capacity(self.crumbs.len() * 2);
        for (i, crumb) in self.crumbs.iter().enumerate() {
            let bg = if i == last {
                &c.active_color
            } else {
                &c.bg_color
            };
            let name = crumb.to_lowercase().replace(' ', "");
            spans.push(Span::styled(
                format!(" <{name}> "),
                Style::new()
                    .fg(color(&c.fg_color))
                    .bg(color(bg))
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(" ", Style::new().bg(self.theme.bg())));
        }
        Line::from(spans)
    }
}

impl Widget for Crumbs<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let area = pad_x(area);
        buf.set_line(area.x, area.y, &self.line(), area.width);
    }
}
