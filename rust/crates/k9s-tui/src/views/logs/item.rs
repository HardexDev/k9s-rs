//! Une ligne de log reçue (`dao.LogItem`) et son rendu (`LogItem.Render`, `LogItems.podColorFor`) :
//! horodatage optionnel, préfixe pod/conteneur coloré, puis le message aux couleurs ANSI.

use ansi_to_tui::IntoText;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use crate::theme::named;

/// `podPalette`. `fushia` n'est pas un nom de couleur tcell : la couleur du terminal, comme en Go.
const POD_PALETTE: [&str; 8] = [
    "teal", "green", "purple", "lime", "blue", "yellow", "fushia", "aqua",
];
/// Largeur de la colonne d'horodatage.
const TIME_WIDTH: usize = 30;
/// `tview.TabSize`.
const TAB: &str = "    ";

/// Une ligne de log (`dao.LogItem`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogItem {
    /// Le pod (flux multi-pods seulement).
    pub pod: String,
    /// Le conteneur.
    pub container: String,
    /// Le pod n'a qu'un conteneur : pas de préfixe de conteneur.
    pub single_container: bool,
    /// La ligne reçue, horodatage du serveur compris, sans fin de ligne.
    pub text: String,
    /// Erreur du flux (`ToErrLogItem`), affichée en orange.
    pub is_error: bool,
}

/// `podColorFor` : couleur stable d'un pod ou d'un conteneur.
#[must_use]
pub fn pod_color(id: &str) -> Color {
    let idx = id.char_indices().fold(0usize, |acc, (i, r)| {
        acc.wrapping_add(i.wrapping_mul(r as usize))
    });
    named(POD_PALETTE[idx % POD_PALETTE.len()])
}

/// Couleur et fond `Reset` d'ANSI : retour au style du log, pas au terminal (`ANSIWriter`).
fn unreset(mut s: Style) -> Style {
    if s.fg == Some(Color::Reset) {
        s.fg = None;
    }
    if s.bg == Some(Color::Reset) {
        s.bg = None;
    }
    s
}

impl LogItem {
    /// `ID` : le pod s'il y en a un, sinon le conteneur.
    #[must_use]
    pub fn id(&self) -> &str {
        if self.pod.is_empty() {
            &self.container
        } else {
            &self.pod
        }
    }

    /// `IsEmpty`.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// L'horodatage (avant la première espace) et le message ; pas d'horodatage si la ligne
    /// commence par une espace ou n'en a pas.
    fn split(&self) -> (Option<&str>, &str) {
        match self.text.find(' ') {
            Some(i) if i > 0 => (Some(&self.text[..i]), &self.text[i + 1..]),
            _ => (None, &self.text),
        }
    }

    /// `Render` : les morceaux stylés de la ligne. Les styles sont relatifs au style du log.
    #[must_use]
    pub fn render(&self, show_time: bool) -> Vec<Span<'static>> {
        let (ts, msg) = self.split();
        let mut out = Vec::new();
        if let (true, Some(ts)) = (show_time, ts) {
            let pad = TIME_WIDTH.saturating_sub(ts.len());
            out.push(Span::styled(
                format!("{ts} {}", " ".repeat(pad)),
                Style::new().fg(named("gray")).add_modifier(Modifier::BOLD),
            ));
        }
        let paint = Style::new().fg(pod_color(self.id()));
        if !self.pod.is_empty() {
            out.push(Span::styled(self.pod.clone(), paint));
        }
        if !self.single_container && !self.container.is_empty() {
            if !self.pod.is_empty() {
                out.push(Span::styled(" ", paint));
            }
            out.push(Span::styled(
                self.container.clone(),
                paint.add_modifier(Modifier::BOLD),
            ));
            out.push(Span::raw(" "));
        } else if !self.pod.is_empty() {
            out.push(Span::raw(" "));
        }
        let msg = msg.replace('\t', TAB);
        if self.is_error {
            out.push(Span::styled(
                msg,
                Style::new()
                    .fg(named("orange"))
                    .add_modifier(Modifier::BOLD),
            ));
            return out;
        }
        match msg.as_bytes().into_text() {
            Ok(t) => out.extend(
                t.lines
                    .into_iter()
                    .flat_map(|l| l.spans)
                    .map(|s| Span::styled(s.content, unreset(s.style))),
            ),
            Err(_) => out.push(Span::raw(msg)),
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(ss: &[Span<'_>]) -> String {
        ss.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn prefixes_et_horodatage() {
        let mut it = LogItem {
            container: "app".into(),
            text: "2026-12-08T10:00:00Z hello\tworld".into(),
            ..LogItem::default()
        };
        assert_eq!(text(&it.render(false)), "app hello    world");
        let with_ts = text(&it.render(true));
        assert!(
            with_ts.starts_with("2026-12-08T10:00:00Z           app "),
            "{with_ts:?}"
        );

        it.single_container = true;
        assert_eq!(text(&it.render(false)), "hello    world");

        it.pod = "web-1".into();
        it.single_container = false;
        let ss = it.render(false);
        assert_eq!(text(&ss), "web-1 app hello    world");
        assert_eq!(ss[0].style.fg, Some(pod_color("web-1")));
        assert!(ss[2].style.add_modifier.contains(Modifier::BOLD));

        it.single_container = true;
        assert_eq!(text(&it.render(false)), "web-1 hello    world");
    }

    #[test]
    fn ansi_et_erreurs() {
        let it = LogItem {
            text: "ts \x1b[31mERR\x1b[0m ok".into(),
            single_container: true,
            ..LogItem::default()
        };
        let ss = it.render(false);
        assert_eq!(text(&ss), "ERR ok");
        assert_eq!(ss[0].style.fg, Some(Color::Red));
        assert_eq!(ss[1].style.fg, None, "le reset ANSI rend la couleur du log");

        let e = LogItem {
            text: "ts stream closed".into(),
            is_error: true,
            ..LogItem::default()
        };
        let ss = e.render(false);
        assert_eq!(text(&ss), "stream closed");
        assert_eq!(ss[0].style.fg, Some(named("orange")));

        let bare = LogItem {
            text: "sans-espace".into(),
            ..LogItem::default()
        };
        assert_eq!(text(&bare.render(true)), "sans-espace");
    }

    #[test]
    fn couleur_stable() {
        assert_eq!(
            pod_color("a"),
            named("teal"),
            "un seul caractère : indice 0"
        );
        assert_eq!(pod_color("web-1"), pod_color("web-1"));
    }
}
