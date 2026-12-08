//! Couleurs : du skin (`k9s_config::styles`) vers ratatui (ADR-011 : seule la TUI traduit un
//! style sémantique en couleur).

use k9s_config::color::Color as SkinColor;
use k9s_config::styles::Styles;
use ratatui::style::{Color, Modifier, Style};

/// `config.Color.Color()` : `default`, `-`, vide et noms inconnus donnent la couleur du
/// terminal ; le reste donne la valeur RGB (`TrueColor()` en Go).
#[must_use]
pub fn color(c: &SkinColor) -> Color {
    c.rgb().map_or(Color::Reset, rgb)
}

/// Couleur tcell codée en dur dans k9s (`tcell.ColorOrangeRed`, tag `[orangered::b]`…).
#[must_use]
pub fn named(name: &str) -> Color {
    color(&SkinColor::new(name))
}

fn rgb(v: u32) -> Color {
    let [_, r, g, b] = v.to_be_bytes();
    Color::Rgb(r, g, b)
}

/// Style sémantique d'une ligne, produit par `k9s-render` (ADR-011) ; seule la TUI le traduit en
/// couleur.
pub use k9s_render::RowStyle;

/// Le skin courant et ses couleurs dérivées. Par défaut, le skin intégré.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    /// Le skin chargé (déjà inversé si `ui.invert`).
    pub styles: Styles,
}

impl Default for Theme {
    fn default() -> Self {
        Self::stock()
    }
}

impl Theme {
    /// Thème d'un skin.
    #[must_use]
    pub const fn new(styles: Styles) -> Self {
        Self { styles }
    }

    /// Thème du skin intégré.
    #[must_use]
    pub fn stock() -> Self {
        Self::new(Styles::new())
    }

    /// Fond de l'application (`body.bgColor`).
    #[must_use]
    pub fn bg(&self) -> Color {
        color(self.styles.bg_color())
    }

    /// Texte de l'application (`body.fgColor`).
    #[must_use]
    pub fn fg(&self) -> Color {
        color(self.styles.fg_color())
    }

    /// Style de base : texte et fond du corps.
    #[must_use]
    pub fn base(&self) -> Style {
        Style::new().fg(self.fg()).bg(self.bg())
    }

    /// Couleur d'une ligne (`ui/config.go` : `model1.*Color` depuis `frame.status`).
    #[must_use]
    pub fn row_color(&self, s: RowStyle) -> Color {
        let st = &self.styles.k9s.frame.status;
        color(match s {
            RowStyle::Std => &st.new_color,
            RowStyle::Added => &st.add_color,
            RowStyle::Modified => &st.modify_color,
            RowStyle::Pending => &st.pending_color,
            RowStyle::Error => &st.error_color,
            RowStyle::Highlight => &st.highlight_color,
            RowStyle::Killed => &st.kill_color,
            RowStyle::Completed => &st.completed_color,
            // Couleur codée en dur par le renderer, hors skin.
            RowStyle::Named(n) => return named(n),
        })
    }

    /// Style d'une ligne : sa couleur sur le fond des tableaux (`views.table.bgColor`).
    #[must_use]
    pub fn row_style(&self, s: RowStyle) -> Style {
        Style::new()
            .fg(self.row_color(s))
            .bg(color(&self.styles.k9s.views.table.bg_color))
    }
}

/// `TextStyle.ToShortString` du menu : `-` normal, `b` gras, `d` atténué (la valeur par défaut,
/// un style vide donnant `d`).
#[must_use]
pub fn text_modifier(short: &str) -> Modifier {
    match short {
        "b" => Modifier::BOLD,
        "d" => Modifier::DIM,
        _ => Modifier::empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn couleurs_du_skin() {
        assert_eq!(color(&SkinColor::new("default")), Color::Reset);
        assert_eq!(color(&SkinColor::new("-")), Color::Reset);
        assert_eq!(color(&SkinColor::new("")), Color::Reset);
        assert_eq!(color(&SkinColor::new("nope")), Color::Reset);
        assert_eq!(color(&SkinColor::new("aqua")), Color::Rgb(0, 255, 255));
        assert_eq!(
            color(&SkinColor::new("#102030")),
            Color::Rgb(0x10, 0x20, 0x30)
        );
        assert_eq!(named("orangered"), Color::Rgb(0xff, 0x45, 0x00));
    }

    #[test]
    fn lignes_du_skin_integre() {
        let t = Theme::stock();
        let cases = [
            (RowStyle::Std, "lightskyblue"),
            (RowStyle::Added, "dodgerblue"),
            (RowStyle::Modified, "greenyellow"),
            (RowStyle::Pending, "darkorange"),
            (RowStyle::Error, "orangered"),
            (RowStyle::Highlight, "aqua"),
            (RowStyle::Killed, "mediumpurple"),
            (RowStyle::Completed, "lightslategray"),
        ];
        for (s, name) in cases {
            assert_eq!(t.row_color(s), named(name), "{s:?}");
        }
        assert_eq!(t.row_style(RowStyle::Error).bg, Some(named("black")));
        assert_eq!(t.bg(), named("black"));
        assert_eq!(t.fg(), named("cadetblue"));
    }
}
