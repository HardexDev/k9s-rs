//! Ligne du flash (`internal/ui/flash.go`) : centrée, couleur et emoji selon le niveau.

use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Widget};

use super::pad_x;
use crate::flash::FlashLevel;
use crate::theme::named;

/// Le flash.
#[derive(Debug, Clone, Copy)]
pub struct Flash<'a> {
    message: Option<(FlashLevel, &'a str)>,
    no_icons: bool,
}

impl<'a> Flash<'a> {
    /// Flash de ce message (`None` : ligne vide).
    #[must_use]
    pub const fn new(message: Option<(FlashLevel, &'a str)>, no_icons: bool) -> Self {
        Self { message, no_icons }
    }

    /// `flashEmoji` ; vide sans icônes (le texte garde alors son espace de tête, comme en Go).
    #[must_use]
    pub const fn emoji(level: FlashLevel, no_icons: bool) -> &'static str {
        if no_icons {
            return "";
        }
        match level {
            FlashLevel::Info => "😎",
            FlashLevel::Warn => "😗",
            FlashLevel::Err => "😡",
        }
    }

    /// `flashColor`.
    #[must_use]
    pub fn color(level: FlashLevel) -> Color {
        named(match level {
            FlashLevel::Info => "navajowhite",
            FlashLevel::Warn => "orange",
            FlashLevel::Err => "orangered",
        })
    }
}

impl Widget for Flash<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let Some((level, text)) = self.message else {
            return;
        };
        let line = Line::styled(
            format!("{} {text}", Self::emoji(level, self.no_icons)),
            Style::new().fg(Self::color(level)),
        );
        Paragraph::new(line)
            .alignment(Alignment::Center)
            .render(pad_x(area), buf);
    }
}
