//! Infos du cluster dans l'en-tête (`internal/view/cluster_info.go`).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use crate::cluster::{ClusterMeta, Delta, NA, perc_delta};
use crate::theme::{Theme, color, named};

/// Largeur minimale du bloc (`clusterInfoWidth`).
pub const CLUSTER_INFO_WIDTH: u16 = 50;
/// Marge ajoutée au nom du cluster pour la largeur du bloc (`clusterInfoPad`).
pub const CLUSTER_INFO_PAD: u16 = 15;

const SECTIONS: [&str; 7] = [
    "Context:", "Cluster:", "User:", "K9s Rev:", "K8s Rev:", "CPU:", "MEM:",
];

/// Le bloc d'infos du cluster.
#[derive(Debug, Clone, Copy)]
pub struct ClusterInfo<'a> {
    meta: Option<(&'a ClusterMeta, &'a ClusterMeta)>,
    read_only: bool,
    no_icons: bool,
    theme: &'a Theme,
}

impl<'a> ClusterInfo<'a> {
    /// Bloc des infos `(courantes, précédentes)` ; `None` avant la première mise à jour.
    #[must_use]
    pub const fn new(
        meta: Option<(&'a ClusterMeta, &'a ClusterMeta)>,
        read_only: bool,
        no_icons: bool,
        theme: &'a Theme,
    ) -> Self {
        Self {
            meta,
            read_only,
            no_icons,
            theme,
        }
    }

    /// Largeur du bloc dans l'en-tête (`buildHeader`).
    #[must_use]
    pub fn width(cluster: &str) -> u16 {
        let n = u16::try_from(cluster.len()).unwrap_or(u16::MAX);
        CLUSTER_INFO_WIDTH.max(n.saturating_add(CLUSTER_INFO_PAD))
    }

    /// `ROIndicator`.
    #[must_use]
    pub const fn ro_indicator(read_only: bool, no_icons: bool) -> &'static str {
        match (no_icons, read_only) {
            (true, _) => "",
            (false, true) => "[R]",
            (false, false) => "[RW]",
        }
    }

    /// Les valeurs, une ligne par section (`ClusterInfoChanged`).
    #[must_use]
    pub fn values(&self) -> [Line<'static>; 7] {
        let Some((cur, prev)) = self.meta else {
            return std::array::from_fn(|_| Line::raw(NA));
        };
        let warn = |s: &str| {
            Line::from(Span::styled(
                s.to_owned(),
                Style::new()
                    .fg(named("orangered"))
                    .add_modifier(Modifier::BOLD),
            ))
        };
        let mut context = cur.context.clone();
        let ic = Self::ro_indicator(self.read_only, self.no_icons);
        if !ic.is_empty() {
            context = format!("{context} {ic}");
        }
        let k9s = match &cur.k9s_latest {
            Some(latest) => Line::from(vec![
                Span::raw(format!("{} ⚡️", or_na(&cur.k9s_version))),
                Span::styled(
                    latest.clone(),
                    Style::new()
                        .fg(named("cadetblue"))
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            None => Line::raw(or_na(&cur.k9s_version)),
        };
        let (cpu, mem) = match (cur.cpu.zip(cur.mem), prev.cpu.zip(prev.mem)) {
            (Some((c, m)), p) => {
                let (pc, pm) = p.unwrap_or((c, m));
                (perc_line(pc, c), perc_line(pm, m))
            }
            (None, _) => (warn(NA), warn(NA)),
        };
        [
            Line::raw(or_na(&context)),
            Line::raw(or_na(&cur.cluster)),
            Line::raw(or_na(&cur.user)),
            k9s,
            Line::raw(or_na(&cur.k8s_version)),
            cpu,
            mem,
        ]
    }
}

fn or_na(s: &str) -> String {
    if s.is_empty() { NA.into() } else { s.into() }
}

/// `AsPercDelta` : `12%` puis `↑` rouge ou `↓` vert, en gras.
fn perc_line(prev: i64, cur: i64) -> Line<'static> {
    let (txt, d) = perc_delta(prev, cur);
    let mut spans = vec![Span::raw(txt)];
    if let Some(d) = d {
        let c = match d {
            Delta::Up => "red",
            Delta::Down => "green",
        };
        spans.push(Span::styled(
            d.symbol(),
            Style::new().fg(named(c)).add_modifier(Modifier::BOLD),
        ));
    }
    Line::from(spans)
}

impl Widget for ClusterInfo<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let info = &self.theme.styles.k9s.info;
        let label = Style::new().fg(color(&info.fg_color));
        // `updateStyle` : les valeurs en gras dans la couleur de section (oui, inversé en Go).
        let value = Style::new()
            .fg(color(&info.section_color))
            .add_modifier(Modifier::BOLD);
        // `SetBorderPadding(0, 0, 1, 0)`, puis la colonne des libellés et un séparateur.
        let x0 = area.x.saturating_add(1);
        let label_w = SECTIONS.iter().map(|s| s.len()).max().unwrap_or(0);
        let label_w = u16::try_from(label_w).unwrap_or(u16::MAX);
        let x1 = x0.saturating_add(label_w).saturating_add(1);
        for (i, (section, line)) in SECTIONS.iter().zip(self.values()).enumerate() {
            let y = area.y + u16::try_from(i).unwrap_or(u16::MAX);
            if y >= area.bottom() || x0 >= area.right() {
                break;
            }
            buf.set_stringn(x0, y, section, usize::from(area.right() - x0), label);
            if x1 < area.right() {
                buf.set_line(x1, y, &line.patch_style(value), area.right() - x1);
            }
        }
    }
}
