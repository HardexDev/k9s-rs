//! Ligne d'état quand l'en-tête est masqué (`internal/ui/indicator.go`).

use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::cluster::{ClusterMeta, Delta, perc_delta};
use crate::flash::FlashLevel;
use crate::theme::{Theme, color, named};

/// La ligne d'état.
#[derive(Debug, Clone, Copy)]
pub struct Indicator<'a> {
    meta: Option<(&'a ClusterMeta, &'a ClusterMeta)>,
    message: Option<(FlashLevel, &'a str)>,
    theme: &'a Theme,
}

impl<'a> Indicator<'a> {
    /// Ligne des infos `(courantes, précédentes)`, ou du message temporaire s'il y en a un.
    #[must_use]
    pub const fn new(
        meta: Option<(&'a ClusterMeta, &'a ClusterMeta)>,
        message: Option<(FlashLevel, &'a str)>,
        theme: &'a Theme,
    ) -> Self {
        Self {
            meta,
            message,
            theme,
        }
    }

    /// Le texte affiché. Tout est en gras : les balises `[c::]` de tview gardent l'attribut.
    #[must_use]
    pub fn line(&self) -> Line<'static> {
        if let Some((level, msg)) = self.message {
            let c = match level {
                FlashLevel::Err => "orangered",
                FlashLevel::Warn => "mediumvioletred",
                FlashLevel::Info => "lawngreen",
            };
            return Line::styled(format!(" <{msg}> "), Style::new().fg(named(c))).bold();
        }
        let Some((cur, prev)) = self.meta else {
            return Line::default();
        };
        let k = &self.theme.styles.k9s;
        let s = |c: Color| Style::new().fg(c);
        // Infos inchangées : `ClusterInfoUpdated`, sans variation. Sinon `ClusterInfoChanged`,
        // avec une bizarrerie gardée (ADR-003) : la variation mémoire part du CPU précédent.
        let (c, m) = (cur.cpu.unwrap_or(0), cur.mem.unwrap_or(0));
        let (pc, pm) = if cur == prev {
            (c, m)
        } else {
            (prev.cpu.unwrap_or(0), prev.cpu.unwrap_or(0))
        };
        let mut spans = vec![
            Span::styled("K9s ", s(color(&k.body.logo_color))),
            Span::styled(
                format!("{} ", cur.k9s_version),
                s(color(&k.info.k9s_rev_color)),
            ),
            Span::styled(
                format!("{}:{}:{} ", cur.context, cur.cluster, cur.k8s_version),
                s(color(&k.info.fg_color)),
            ),
        ];
        spans.extend(perc(pc, c, s(color(&k.info.cpu_color))));
        spans.push(Span::styled("::", s(color(&k.body.fg_color))));
        spans.extend(perc(pm, m, s(color(&k.info.mem_color))));
        Line::from(spans).bold()
    }
}

fn perc(prev: i64, cur: i64, style: Style) -> Vec<Span<'static>> {
    let (txt, d) = perc_delta(prev, cur);
    let mut out = vec![Span::styled(txt, style)];
    if let Some(d) = d {
        let c = match d {
            Delta::Up => "red",
            Delta::Down => "green",
        };
        out.push(Span::styled(d.symbol(), Style::new().fg(named(c))));
    }
    out
}

impl Widget for Indicator<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        Paragraph::new(self.line())
            .alignment(Alignment::Center)
            .render(area, buf);
    }
}
