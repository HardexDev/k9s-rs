//! Le widget des lignes de log (ADR-016, issu du spike S3) : ring buffer de lignes parsées une
//! fois, texte brut gardé pour le filtre et le surlignage, rendu direct dans le `Buffer` des
//! seules rangées visibles. Remplace le `tview.TextView` de `view/logger.go`.
//!
//! Position : une ligne logique (son numéro de séquence) et une rangée à l'intérieur ; changer
//! le retour à la ligne ou filtrer ne fait pas sauter la vue. Retour à la ligne par caractère,
//! comme tview (`wordWrap` n'est jamais activé par k9s). Défilement de tview : suivre la fin
//! (`trackEnd`), décalage de colonne sans retour à la ligne (`columnOffset`).

use std::cell::Cell;
use std::collections::VecDeque;

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::Span;
use regex::Regex;
use unicode_width::UnicodeWidthChar;

/// Une ligne affichée.
#[derive(Debug, Clone)]
pub struct LogLine {
    /// Numéro de séquence (celui de l'item du modèle, ou d'une ligne propre à la vue).
    pub seq: u64,
    spans: Vec<Span<'static>>,
    plain: String,
}

impl LogLine {
    /// Une ligne et ses morceaux stylés.
    #[must_use]
    pub fn new(seq: u64, spans: Vec<Span<'static>>) -> Self {
        let plain = spans.iter().map(|s| s.content.as_ref()).collect();
        Self { seq, spans, plain }
    }

    /// Le texte brut.
    #[must_use]
    pub fn plain(&self) -> &str {
        &self.plain
    }

    /// Rangées à l'écran pour `cols` colonnes : la coupe exacte du rendu (caractères larges).
    fn rows(&self, wrap: bool, cols: usize) -> usize {
        if !wrap || cols == 0 {
            return 1;
        }
        let (mut rows, mut x) = (1, 0);
        for w in self.plain.chars().filter_map(UnicodeWidthChar::width) {
            if x + w > cols {
                rows += 1;
                x = 0;
            }
            x += w;
        }
        rows
    }
}

/// Le filtre `/` des logs (`LogItems.Filter`) : regex insensible à la casse, `!` pour inverser,
/// `-f` pour le flou.
#[derive(Debug, Clone, Default)]
pub enum Matcher {
    /// Pas de filtre (ou regex invalide : ignorée).
    #[default]
    All,
    /// `(?i)motif`, inversé si `!motif`.
    Regex {
        /// La regex.
        re: Regex,
        /// Garde les lignes qui ne correspondent pas.
        invert: bool,
    },
    /// `-f motif`.
    Fuzzy(String),
}

impl Matcher {
    /// Le filtre d'un texte saisi.
    #[must_use]
    pub fn new(q: &str) -> Self {
        if q.is_empty() {
            return Self::All;
        }
        if let Some(f) = k9s_render::is_fuzzy_selector(q) {
            return Self::Fuzzy(f.trim().to_owned());
        }
        let (invert, q) = match q.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, q),
        };
        Regex::new(&format!("(?i){q}")).map_or(Self::All, |re| Self::Regex { re, invert })
    }

    /// La ligne passe le filtre.
    #[must_use]
    pub fn accepts(&self, plain: &str) -> bool {
        match self {
            Self::All => true,
            Self::Regex { re, invert } => re.is_match(plain) != *invert,
            Self::Fuzzy(p) => !k9s_render::fuzzy_find(p, &[plain]).is_empty(),
        }
    }

    /// Plages (en octets) à surligner.
    #[must_use]
    pub fn ranges(&self, plain: &str) -> Vec<(usize, usize)> {
        match self {
            Self::All | Self::Regex { invert: true, .. } => Vec::new(),
            Self::Regex { re, .. } => re
                .find_iter(plain)
                .map(|m| (m.start(), m.end()))
                .filter(|(s, e)| s < e)
                .collect(),
            Self::Fuzzy(p) => k9s_render::fuzzy_find(p, &[plain])
                .into_iter()
                .flat_map(|m| m.matched_indexes)
                .map(|i| (i, i + plain[i..].chars().next().map_or(1, char::len_utf8)))
                .collect(),
        }
    }
}

/// Haut de la vue : une ligne logique et une rangée à l'intérieur.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Anchor {
    seq: u64,
    sub_row: usize,
}

/// Le widget.
#[derive(Debug)]
pub struct LogPane {
    lines: VecDeque<LogLine>,
    cap: usize,
    wrap: bool,
    track_end: bool,
    col: usize,
    top: Cell<Anchor>,
    /// Colonnes et rangées du dernier rendu, pour le défilement par page.
    size: Cell<(usize, usize)>,
}

impl LogPane {
    /// Un widget vide qui garde au plus `cap` lignes.
    #[must_use]
    pub fn new(cap: usize, wrap: bool) -> Self {
        Self {
            lines: VecDeque::new(),
            cap: cap.max(1),
            wrap,
            track_end: true,
            col: 0,
            top: Cell::default(),
            size: Cell::new((80, 24)),
        }
    }

    /// Nombre de lignes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Aucune ligne.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Les lignes, de la plus ancienne à la plus récente.
    pub fn lines(&self) -> impl Iterator<Item = &LogLine> {
        self.lines.iter()
    }

    /// Ajoute une ligne ; la plus ancienne sort si le buffer est plein.
    pub fn push(&mut self, line: LogLine) {
        if self.lines.len() >= self.cap {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    /// Vide le widget (la position est gardée : elle se recale sur les lignes suivantes).
    pub fn clear(&mut self) {
        self.lines.clear();
    }

    /// Retour à la ligne.
    #[must_use]
    pub const fn wrap(&self) -> bool {
        self.wrap
    }

    /// Change le retour à la ligne ; la ligne du haut reste la même.
    pub fn set_wrap(&mut self, wrap: bool) {
        self.wrap = wrap;
        let mut a = self.top.get();
        a.sub_row = 0;
        self.top.set(a);
    }

    /// Suit la fin.
    #[must_use]
    pub const fn tracks_end(&self) -> bool {
        self.track_end
    }

    /// Décalage de colonne.
    #[must_use]
    pub const fn column(&self) -> usize {
        self.col
    }

    /// `ScrollToEnd` ; `keep_column` : `ColumnLock` (le décalage de colonne est gardé).
    pub const fn scroll_to_end(&mut self, keep_column: bool) {
        self.track_end = true;
        if !keep_column {
            self.col = 0;
        }
    }

    /// Fige la vue là où elle est.
    pub fn freeze(&mut self) {
        if self.track_end {
            let (cols, height) = self.size.get();
            self.top.set(self.bottom_anchor(cols, height));
        }
        self.track_end = false;
    }

    /// Haut du buffer (`g`, Home).
    pub fn home(&mut self) {
        self.track_end = false;
        self.col = 0;
        let seq = self.lines.front().map_or(0, |l| l.seq);
        self.top.set(Anchor { seq, sub_row: 0 });
    }

    /// Décale la vue de `delta` colonnes (sans retour à la ligne).
    pub const fn shift_column(&mut self, delta: isize) {
        self.col = self.col.saturating_add_signed(delta);
    }

    /// Rangées visibles du dernier rendu.
    #[must_use]
    pub fn page(&self) -> usize {
        self.size.get().1
    }

    /// Colonnes du dernier rendu.
    #[must_use]
    pub fn width(&self) -> usize {
        self.size.get().0
    }

    /// Indice de la première ligne de séquence `>= seq`.
    fn index(&self, seq: u64) -> usize {
        self.lines.partition_point(|l| l.seq < seq)
    }

    /// L'ancre en (indice, rangée), recalée si sa ligne a disparu.
    fn resolve(&self, a: Anchor, cols: usize) -> (usize, usize) {
        let i = self.index(a.seq);
        match self.lines.get(i) {
            Some(l) if l.seq == a.seq => (i, a.sub_row.min(l.rows(self.wrap, cols) - 1)),
            _ => (i, 0),
        }
    }

    fn anchor_at(&self, i: usize, sub_row: usize) -> Anchor {
        let seq = self
            .lines
            .get(i)
            .map_or_else(|| self.lines.back().map_or(0, |l| l.seq + 1), |l| l.seq);
        Anchor { seq, sub_row }
    }

    /// L'ancre qui colle la dernière ligne en bas.
    fn bottom_anchor(&self, cols: usize, height: usize) -> Anchor {
        let mut remaining = height;
        let mut i = self.lines.len();
        while i > 0 && remaining > 0 {
            let rows = self.lines[i - 1].rows(self.wrap, cols);
            if rows > remaining {
                return self.anchor_at(i - 1, rows - remaining);
            }
            remaining -= rows;
            i -= 1;
        }
        self.anchor_at(i, 0)
    }

    /// Fait défiler de `delta` rangées (négatif : vers le haut). Arriver en bas reprend le
    /// suivi de la fin, comme tview.
    pub fn scroll(&mut self, delta: isize) {
        let (cols, height) = self.size.get();
        let start = if self.track_end {
            self.bottom_anchor(cols, height)
        } else {
            self.top.get()
        };
        let (mut i, mut sub) = self.resolve(start, cols);
        let bottom = self.resolve(self.bottom_anchor(cols, height), cols);
        if delta < 0 {
            self.track_end = false;
            for _ in 0..delta.unsigned_abs() {
                if sub > 0 {
                    sub -= 1;
                } else if i > 0 {
                    i -= 1;
                    sub = self.lines[i].rows(self.wrap, cols) - 1;
                }
            }
        } else {
            for _ in 0..delta {
                if (i, sub) >= bottom {
                    break;
                }
                if sub + 1 < self.lines[i].rows(self.wrap, cols) {
                    sub += 1;
                } else {
                    i += 1;
                    sub = 0;
                }
            }
            if (i, sub) >= bottom {
                self.track_end = true;
            }
        }
        self.top.set(self.anchor_at(i, sub));
    }

    /// Dessine les rangées visibles dans `area` ; `base` est le style du log, `hl` celui des
    /// correspondances du filtre.
    pub fn render(&self, area: Rect, buf: &mut Buffer, base: Style, matcher: &Matcher, hl: Style) {
        let cols = usize::from(area.width);
        let height = usize::from(area.height);
        self.size.set((cols, height));
        buf.set_style(area, base);
        if cols == 0 || height == 0 {
            return;
        }
        let top = if self.track_end {
            let b = self.bottom_anchor(cols, height);
            self.top.set(b);
            b
        } else {
            self.top.get()
        };
        let (mut i, mut skip) = self.resolve(top, cols);
        let mut y = 0;
        while y < height {
            let Some(line) = self.lines.get(i) else { break };
            let ranges = matcher.ranges(&line.plain);
            let mut draw = |x: usize, row: usize, ch: char, style: Style| {
                if row < skip {
                    return true;
                }
                let sy = y + row - skip;
                if sy >= height {
                    return false;
                }
                let (Ok(px), Ok(py)) = (u16::try_from(x), u16::try_from(sy)) else {
                    return false;
                };
                if let Some(c) = buf.cell_mut(Position::new(area.x + px, area.y + py)) {
                    c.set_char(ch).set_style(style);
                }
                true
            };
            let (mut row, mut lc, mut byte) = (0, 0, 0);
            'spans: for span in &line.spans {
                let style = base.patch(span.style);
                for (off, ch) in span.content.char_indices() {
                    let Some(w) = ch.width() else { continue };
                    let at = byte + off;
                    let st = if ranges.iter().any(|&(s, e)| at >= s && at < e) {
                        style.patch(hl)
                    } else {
                        style
                    };
                    if self.wrap {
                        if lc + w > cols {
                            row += 1;
                            lc = 0;
                        }
                        if !draw(lc, row, ch, st) {
                            break 'spans;
                        }
                    } else if lc >= self.col {
                        let x = lc - self.col;
                        if x + w > cols || !draw(x, 0, ch, st) {
                            break 'spans;
                        }
                    }
                    lc += w;
                }
                byte += span.content.len();
            }
            y += line.rows(self.wrap, cols) - skip;
            skip = 0;
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::style::Color;

    use super::*;

    fn pane(lines: &[&str], wrap: bool) -> LogPane {
        let mut p = LogPane::new(100, wrap);
        for (i, l) in lines.iter().enumerate() {
            p.push(LogLine::new(i as u64, vec![Span::raw((*l).to_owned())]));
        }
        p
    }

    fn draw(p: &LogPane, w: u16, h: u16, m: &Matcher) -> Buffer {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        let hl = Style::new().fg(Color::Indexed(209));
        p.render(Rect::new(0, 0, w, h), &mut buf, Style::new(), m, hl);
        buf
    }

    fn row(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol().to_owned())
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    #[test]
    fn wrap_et_surlignage_a_cheval() {
        let p = pane(&["ERROR abcdefghij", "court"], true);
        let buf = draw(&p, 8, 3, &Matcher::new("CDE"));
        assert_eq!(row(&buf, 0), "ERROR ab");
        assert_eq!(row(&buf, 1), "cdefghij");
        assert_eq!(row(&buf, 2), "court");
        assert_eq!(buf[(0, 1)].fg, Color::Indexed(209), "insensible à la casse");
        assert_eq!(buf[(3, 1)].fg, Color::Reset);
    }

    #[test]
    fn sans_wrap_coupe_et_decale() {
        let mut p = pane(&["0123456789", "suite"], false);
        let buf = draw(&p, 4, 2, &Matcher::All);
        assert_eq!(
            (row(&buf, 0).as_str(), row(&buf, 1).as_str()),
            ("0123", "suit")
        );
        p.shift_column(3);
        let buf = draw(&p, 4, 2, &Matcher::All);
        assert_eq!(
            (row(&buf, 0).as_str(), row(&buf, 1).as_str()),
            ("3456", "te")
        );
        p.scroll_to_end(true);
        assert_eq!(p.column(), 3, "ColumnLock garde la colonne");
        p.scroll_to_end(false);
        assert_eq!(p.column(), 0);
    }

    #[test]
    fn suit_la_fin_puis_se_fige() {
        let mut p = pane(&["l0", "l1", "l2", "l3", "l4"], true);
        let buf = draw(&p, 4, 2, &Matcher::All);
        assert_eq!((row(&buf, 0).as_str(), row(&buf, 1).as_str()), ("l3", "l4"));
        p.scroll(-2);
        assert!(!p.tracks_end());
        p.push(LogLine::new(5, vec![Span::raw("l5")]));
        let buf = draw(&p, 4, 2, &Matcher::All);
        assert_eq!(
            row(&buf, 0),
            "l1",
            "la vue ne bouge pas quand des lignes arrivent"
        );
        p.scroll(10);
        assert!(p.tracks_end(), "arriver en bas reprend le suivi");
        let buf = draw(&p, 4, 2, &Matcher::All);
        assert_eq!(row(&buf, 1), "l5");
        p.home();
        let buf = draw(&p, 4, 2, &Matcher::All);
        assert_eq!(row(&buf, 0), "l0");
    }

    #[test]
    fn caracteres_larges_et_borne() {
        let mut p = LogPane::new(2, true);
        for (i, s) in ["a", "b", "漢字漢字"].iter().enumerate() {
            p.push(LogLine::new(i as u64, vec![Span::raw((*s).to_owned())]));
        }
        assert_eq!(p.len(), 2, "le buffer est borné");
        let buf = draw(&p, 5, 3, &Matcher::All);
        assert_eq!(row(&buf, 0), "b");
        assert_eq!(row(&buf, 1).replace(' ', ""), "漢字");
        assert_eq!(row(&buf, 2).replace(' ', ""), "漢字");
    }

    #[test]
    fn filtres() {
        assert!(Matcher::new("err").accepts("ERROR x"));
        assert!(!Matcher::new("!err").accepts("ERROR x"));
        assert!(Matcher::new("!err").accepts("ok"));
        assert!(Matcher::new("-f eor").accepts("ERROR x"));
        assert_eq!(Matcher::new("-f eo").ranges("ERROR"), [(0, 1), (3, 4)]);
        assert!(
            matches!(Matcher::new("a("), Matcher::All),
            "regex invalide ignorée"
        );
    }
}
