//! Logo de l'en-tête (`internal/ui/logo.go`) : l'art, et une ligne d'état sous l'art qui
//! colore aussi l'art (alertes CPU/mémoire…).

use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Widget};

use crate::app::LOGO_ART_HEIGHT;
use crate::flash::FlashLevel;
use crate::theme::{Theme, color};

/// Le logo.
#[derive(Debug, Clone, Copy)]
pub struct Logo<'a> {
    lines: &'a [String],
    status: Option<(FlashLevel, &'a str)>,
    theme: &'a Theme,
}

impl<'a> Logo<'a> {
    /// Logo de cet art, avec un état éventuel (`Err`, `Warn`, `Info` en Go ; `None` = `Reset`).
    #[must_use]
    pub const fn new(
        lines: &'a [String],
        status: Option<(FlashLevel, &'a str)>,
        theme: &'a Theme,
    ) -> Self {
        Self {
            lines,
            status,
            theme,
        }
    }
}

impl Widget for Logo<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let body = &self.theme.styles.k9s.body;
        let art_color = match self.status {
            None => &body.logo_color,
            Some((FlashLevel::Info, _)) => &body.logo_color_info,
            Some((FlashLevel::Warn, _)) => &body.logo_color_warn,
            Some((FlashLevel::Err, _)) => &body.logo_color_error,
        };
        let art = Style::new()
            .fg(color(art_color))
            .add_modifier(Modifier::BOLD);
        for (i, l) in self.lines.iter().take(LOGO_ART_HEIGHT).enumerate() {
            let y = area.y + u16::try_from(i).unwrap_or(u16::MAX);
            if y >= area.bottom() {
                break;
            }
            buf.set_stringn(area.x, y, l, usize::from(area.width), art);
        }

        let Some((_, msg)) = self.status else {
            return;
        };
        let row = Rect {
            y: area.y + u16::try_from(LOGO_ART_HEIGHT).unwrap_or(u16::MAX),
            height: 1,
            ..area
        };
        if row.y >= area.bottom() {
            return;
        }
        // `refreshStatus` : toute la ligne prend la couleur du niveau.
        buf.set_style(row, Style::new().bg(color(art_color)));
        Paragraph::new(Line::styled(
            msg.to_owned(),
            Style::new()
                .fg(color(&body.logo_color_msg))
                .add_modifier(Modifier::BOLD),
        ))
        .alignment(Alignment::Center)
        .render(row, buf);
    }
}
