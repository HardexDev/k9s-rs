//! Barre `:` / `/` (`internal/ui/prompt.go`) : cadre coloré selon le tampon, icône, préfixe,
//! texte en gras puis la suggestion.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Widget};

use super::pad_x;
use crate::buffer::{BufferKind, CmdBuff};
use crate::theme::{Theme, color};

/// Hauteur de la barre (cadre compris).
pub const PROMPT_HEIGHT: u16 = 3;

/// La barre de commande ou de filtre.
#[derive(Debug, Clone, Copy)]
pub struct Prompt<'a> {
    buff: &'a CmdBuff,
    no_icons: bool,
    theme: &'a Theme,
}

impl<'a> Prompt<'a> {
    /// Barre de ce tampon.
    #[must_use]
    pub const fn new(buff: &'a CmdBuff, no_icons: bool, theme: &'a Theme) -> Self {
        Self {
            buff,
            no_icons,
            theme,
        }
    }

    /// `prefixesFor` : icône et préfixe.
    #[must_use]
    pub const fn prefixes(kind: BufferKind, no_icons: bool) -> (&'static str, char) {
        let (ic, p) = match kind {
            BufferKind::Command => ("🐶", '>'),
            BufferKind::Filter => ("🐩", '/'),
        };
        (if no_icons { " " } else { ic }, p)
    }

    /// La ligne affichée : `🐶> ` puis le texte en gras, puis la suggestion.
    #[must_use]
    pub fn line(&self) -> Line<'static> {
        let p = &self.theme.styles.k9s.prompt;
        let (ic, prefix) = Self::prefixes(self.buff.kind(), self.no_icons);
        let mut spans = vec![
            Span::raw(format!("{ic}{prefix} ")),
            Span::styled(
                self.buff.text().to_owned(),
                Style::new().add_modifier(Modifier::BOLD),
            ),
        ];
        if !self.buff.suggestion().is_empty() {
            spans.push(Span::styled(
                self.buff.suggestion().to_owned(),
                Style::new().fg(color(&p.suggest_color)),
            ));
        }
        Line::from(spans).style(Style::new().fg(color(&p.fg_color)))
    }

    /// Position du curseur, après le texte saisi (avant la suggestion).
    #[must_use]
    pub fn cursor(&self, area: Rect) -> Position {
        let inner = pad_x(Block::new().borders(Borders::ALL).inner(area));
        let l = self.line();
        let w = l.spans.iter().take(2).map(Span::width).sum::<usize>();
        let w = u16::try_from(w).unwrap_or(u16::MAX);
        Position::new(
            inner
                .x
                .saturating_add(w)
                .min(inner.right().saturating_sub(1)),
            inner.y,
        )
    }
}

impl Widget for Prompt<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let p = &self.theme.styles.k9s.prompt;
        let border = match self.buff.kind() {
            BufferKind::Command => &p.border.command_color,
            BufferKind::Filter => &p.border.default_color,
        };
        let block = Block::new()
            .borders(Borders::ALL)
            .border_style(Style::new().fg(color(border)))
            .style(Style::new().bg(color(&p.bg_color)));
        let inner = pad_x(block.inner(area));
        block.render(area, buf);
        buf.set_line(inner.x, inner.y, &self.line(), inner.width);
    }
}
