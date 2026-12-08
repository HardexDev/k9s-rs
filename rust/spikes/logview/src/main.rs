//! Spike S3 (jetable) : un widget de logs ratatui, le morceau le plus risqué du port
//! (`internal/view/log.go`, `internal/model/log.go`).
//!
//! - ring buffer de N lignes (5000 = le maximum de k9s), lignes ANSI parsées une seule fois ;
//! - rendu en O(lignes visibles) : jamais de mise en page du buffer entier ;
//! - position ancrée sur une ligne logique (ligne + rangée dans la ligne) : changer le retour à la
//!   ligne ne fait pas sauter la vue ;
//! - recherche par regex, correspondances surlignées, n / N pour naviguer.
//!
//! Usage : logview            interactif (q pour quitter)
//!         logview --bench    mesure headless, sort en erreur si un critère échoue

use std::{
    collections::VecDeque,
    io,
    sync::mpsc,
    time::{Duration, Instant},
};

use ansi_to_tui::IntoText;
use anyhow::{Result, bail};
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::{
    Terminal,
    backend::TestBackend,
    buffer::Buffer,
    layout::{Constraint, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use regex::Regex;
use unicode_width::UnicodeWidthStr;

const CAPACITY: usize = 5000;

/// Une ligne de log : ses spans stylés (ANSI déjà parsé) et son texte brut, pour la recherche.
struct LogLine {
    spans: Vec<Span<'static>>,
    plain: String,
    width: usize,
}

impl LogLine {
    fn parse(raw: &str) -> Self {
        let spans: Vec<Span<'static>> = match raw.as_bytes().into_text() {
            Ok(text) => text.lines.into_iter().flat_map(|l| l.spans).collect(),
            Err(_) => vec![Span::raw(raw.to_owned())],
        };
        let plain: String = spans.iter().map(|s| s.content.as_ref()).collect();
        let width = plain.width();
        Self { spans, plain, width }
    }

    /// Nombre de rangées à l'écran pour une largeur donnée.
    fn rows(&self, wrap: bool, cols: usize) -> usize {
        if !wrap || cols == 0 { 1 } else { self.width.div_ceil(cols).max(1) }
    }
}

/// Position du haut de la vue : une ligne logique et une rangée à l'intérieur (si wrap).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Anchor {
    /// Numéro absolu de la ligne depuis le début du flux (survit au décalage du ring buffer).
    seq: u64,
    sub_row: usize,
}

struct LogView {
    lines: VecDeque<LogLine>,
    /// Numéro absolu de `lines[0]`.
    first_seq: u64,
    wrap: bool,
    autoscroll: bool,
    top: Anchor,
    search: Option<Regex>,
    /// Numéros absolus des lignes qui correspondent à la recherche.
    matches: Vec<u64>,
    current_match: Option<usize>,
}

impl LogView {
    fn new() -> Self {
        Self {
            lines: VecDeque::with_capacity(CAPACITY),
            first_seq: 0,
            wrap: true,
            autoscroll: true,
            top: Anchor { seq: 0, sub_row: 0 },
            search: None,
            matches: Vec::new(),
            current_match: None,
        }
    }

    fn last_seq(&self) -> u64 {
        self.first_seq + self.lines.len() as u64
    }

    fn line(&self, seq: u64) -> Option<&LogLine> {
        seq.checked_sub(self.first_seq).and_then(|i| self.lines.get(i as usize))
    }

    fn push(&mut self, raw: &str) {
        if self.lines.len() == CAPACITY {
            self.lines.pop_front();
            self.first_seq += 1;
            self.matches.retain(|&s| s >= self.first_seq);
            if self.top.seq < self.first_seq {
                self.top = Anchor { seq: self.first_seq, sub_row: 0 };
            }
        }
        let line = LogLine::parse(raw);
        let seq = self.last_seq();
        if self.search.as_ref().is_some_and(|re| re.is_match(&line.plain)) {
            self.matches.push(seq);
        }
        self.lines.push_back(line);
    }

    fn set_search(&mut self, pattern: &str) -> Result<()> {
        if pattern.is_empty() {
            self.search = None;
            self.matches.clear();
            self.current_match = None;
            return Ok(());
        }
        let re = Regex::new(pattern)?;
        self.matches = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| re.is_match(&l.plain))
            .map(|(i, _)| self.first_seq + i as u64)
            .collect();
        self.search = Some(re);
        self.current_match = None;
        Ok(())
    }

    /// Va à la correspondance suivante (ou précédente) et coupe l'autoscroll.
    fn jump_match(&mut self, forward: bool) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len();
        let next = match (self.current_match, forward) {
            (None, true) => self.matches.iter().position(|&s| s >= self.top.seq).unwrap_or(0),
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.current_match = Some(next);
        self.autoscroll = false;
        self.top = Anchor { seq: self.matches[next], sub_row: 0 };
    }

    /// L'ancre qui colle la dernière ligne en bas de la zone.
    fn bottom_anchor(&self, cols: usize, height: usize) -> Anchor {
        let mut remaining = height;
        let mut seq = self.last_seq();
        while seq > self.first_seq && remaining > 0 {
            let rows = self.line(seq - 1).map_or(1, |l| l.rows(self.wrap, cols));
            if rows > remaining {
                return Anchor { seq: seq - 1, sub_row: rows - remaining };
            }
            remaining -= rows;
            seq -= 1;
        }
        Anchor { seq, sub_row: 0 }
    }

    /// Fait défiler de `delta` rangées visuelles, ligne logique par ligne logique.
    fn scroll(&mut self, delta: isize, cols: usize, height: usize) {
        self.autoscroll = false;
        let mut a = self.top;
        if delta < 0 {
            for _ in 0..delta.unsigned_abs() {
                if a.sub_row > 0 {
                    a.sub_row -= 1;
                } else if a.seq > self.first_seq {
                    a.seq -= 1;
                    a.sub_row = self.line(a.seq).map_or(0, |l| l.rows(self.wrap, cols) - 1);
                }
            }
        } else {
            let max = self.bottom_anchor(cols, height);
            for _ in 0..delta {
                if (a.seq, a.sub_row) >= (max.seq, max.sub_row) {
                    break;
                }
                let rows = self.line(a.seq).map_or(1, |l| l.rows(self.wrap, cols));
                if a.sub_row + 1 < rows {
                    a.sub_row += 1;
                } else {
                    a = Anchor { seq: a.seq + 1, sub_row: 0 };
                }
            }
        }
        self.top = a;
    }

    fn toggle_wrap(&mut self) {
        self.wrap = !self.wrap;
        // La ligne logique du haut reste la même : seule la rangée interne est remise à zéro.
        self.top.sub_row = 0;
    }

    /// Dessine les lignes visibles dans `area`. Coût : O(rangées visibles).
    fn render(&mut self, area: Rect, buf: &mut Buffer) {
        let cols = area.width as usize;
        let height = area.height as usize;
        if self.autoscroll {
            self.top = self.bottom_anchor(cols, height);
        }
        let hl = Style::default().bg(Color::Yellow).fg(Color::Black);
        let current_hl = hl.add_modifier(Modifier::BOLD).bg(Color::LightRed);
        let current_seq = self.current_match.and_then(|i| self.matches.get(i).copied());

        let mut y = 0usize;
        let mut seq = self.top.seq;
        let mut skip_rows = self.top.sub_row;
        while y < height {
            let Some(line) = self.line(seq) else { break };
            // Plages surlignées, en octets dans le texte brut.
            let ranges: Vec<(usize, usize)> = self
                .search
                .as_ref()
                .map(|re| re.find_iter(&line.plain).map(|m| (m.start(), m.end())).collect())
                .unwrap_or_default();
            let mark = if Some(seq) == current_seq { current_hl } else { hl };

            let mut row = 0usize;
            let mut x = 0usize;
            let mut byte = 0usize;
            'spans: for span in &line.spans {
                for g in span.content.as_ref().char_indices() {
                    let (off, ch) = g;
                    let at = byte + off;
                    let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
                    if x + w > cols {
                        if !self.wrap {
                            break 'spans;
                        }
                        row += 1;
                        x = 0;
                    }
                    if row >= skip_rows {
                        let screen_y = y + row - skip_rows;
                        if screen_y >= height {
                            break 'spans;
                        }
                        let mut style = span.style;
                        if ranges.iter().any(|&(s, e)| at >= s && at < e) {
                            style = style.patch(mark);
                        }
                        if let Some(cell) = buf.cell_mut(Position::new(area.x + x as u16, area.y + screen_y as u16)) {
                            cell.set_char(ch).set_style(style);
                        }
                    }
                    x += w;
                }
                byte += span.content.len();
            }
            y += line.rows(self.wrap, cols) - skip_rows;
            skip_rows = 0;
            seq += 1;
        }
    }
}

/// Une ligne de log réaliste avec des couleurs ANSI : niveau coloré, parfois très longue.
fn fake_line(i: u64) -> String {
    let (lvl, color) = match i % 7 {
        0 => ("ERROR", 31),
        1 | 2 => ("WARN ", 33),
        _ => ("INFO ", 32),
    };
    let tail = if i % 5 == 0 { " payload=".to_owned() + &"x".repeat(250) } else { String::new() };
    format!(
        "2026-12-08T10:{:02}:{:02}.{:03}Z \x1b[{color}m{lvl}\x1b[0m \x1b[36mreq={i:06}\x1b[0m orchestrator: order {} processed in {}ms{tail} ✓ é漢",
        (i / 60) % 60,
        i % 60,
        i % 1000,
        i * 7 % 100_000,
        i % 900
    )
}

fn bench() -> Result<()> {
    let (w, h) = (200u16, 50u16);
    let mut view = LogView::new();
    let t = Instant::now();
    for i in 0..(CAPACITY as u64 * 2) {
        view.push(&fake_line(i));
    }
    let ingest = t.elapsed();
    println!("ingestion : {} lignes en {:?} ({:.0} lignes/s), buffer {} lignes", CAPACITY * 2, ingest, (CAPACITY * 2) as f64 / ingest.as_secs_f64(), view.lines.len());

    let mut term = Terminal::new(TestBackend::new(w, h))?;
    let mut frame_times = Vec::new();
    view.set_search("ERROR|req=0049")?;
    for (wrap, autoscroll) in [(true, true), (false, true), (true, false)] {
        view.wrap = wrap;
        view.autoscroll = autoscroll;
        if !autoscroll {
            view.top = Anchor { seq: view.first_seq + 2500, sub_row: 0 };
        }
        let start = Instant::now();
        let frames = 1000;
        for i in 0..frames {
            // Le flux continue pendant le rendu, comme en vrai.
            view.push(&fake_line(100_000 + i));
            term.draw(|f| view.render(f.area(), f.buffer_mut()))?;
        }
        let per = start.elapsed() / frames as u32;
        frame_times.push(per);
        println!("rendu {w}x{h} wrap={wrap} autoscroll={autoscroll} recherche=on : {per:?} par image ({:.0} fps max)", 1.0 / per.as_secs_f64());
    }

    // Critère 2 : changer le wrap ne change pas la ligne logique du haut.
    view.autoscroll = false;
    view.top = Anchor { seq: view.first_seq + 1234, sub_row: 0 };
    view.scroll(3, w as usize, h as usize);
    let before = view.top.seq;
    view.toggle_wrap();
    view.toggle_wrap();
    let after = view.top.seq;
    println!("ancre avant/après double bascule du wrap : ligne {before} → {after}");

    // Critère 3 : navigation de correspondance en correspondance.
    view.current_match = None;
    view.jump_match(true);
    let first = view.top.seq;
    view.jump_match(true);
    let second = view.top.seq;
    view.jump_match(false);
    let back = view.top.seq;
    println!("correspondances : {} · n → {first}, n → {second}, N → {back}", view.matches.len());

    let slowest = frame_times.iter().max().copied().unwrap_or_default();
    if slowest > Duration::from_micros(16_666) {
        bail!("critère 60 fps raté : {slowest:?} par image");
    }
    if before != after {
        bail!("critère « pas de saut » raté");
    }
    if !(second > first && back == first) {
        bail!("critère navigation raté");
    }
    println!("OK : les 3 critères tiennent");
    Ok(())
}

fn interactive() -> Result<()> {
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut i = 0u64;
        loop {
            for _ in 0..20 {
                if tx.send(fake_line(i)).is_err() {
                    return;
                }
                i += 1;
            }
            std::thread::sleep(Duration::from_millis(10)); // ~2000 lignes/s
        }
    });

    let mut terminal = ratatui::init();
    let mut view = LogView::new();
    let mut prompt: Option<String> = None;
    let mut last = Instant::now();
    let mut fps = 0.0;
    let result: Result<()> = (|| {
        loop {
            while let Ok(l) = rx.try_recv() {
                view.push(&l);
            }
            let size = terminal.size()?;
            let body_h = size.height.saturating_sub(3) as usize;
            terminal.draw(|f| {
                let [body, status] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
                let block = Block::default().borders(Borders::ALL).title(format!(
                    " logs · {} lignes · wrap {} · autoscroll {} · {} corresp. · {:.0} fps ",
                    view.lines.len(),
                    if view.wrap { "on" } else { "off" },
                    if view.autoscroll { "on" } else { "off" },
                    view.matches.len(),
                    fps
                ));
                let inner = block.inner(body);
                f.render_widget(block, body);
                view.render(inner, f.buffer_mut());
                let help = match &prompt {
                    Some(p) => format!("/{p}▏"),
                    None => "q quitter · w wrap · s autoscroll · / chercher · n/N corresp. · ↑↓ PgUp PgDn · g/G".into(),
                };
                f.render_widget(Paragraph::new(Line::raw(help)), status);
            })?;
            let now = Instant::now();
            fps = 0.9 * fps + 0.1 / now.duration_since(last).as_secs_f64().max(1e-6);
            last = now;

            if !event::poll(Duration::from_millis(16))? {
                continue;
            }
            let Event::Key(k) = event::read()? else { continue };
            if k.kind != KeyEventKind::Press {
                continue;
            }
            let cols = size.width.saturating_sub(2) as usize;
            if let Some(p) = prompt.as_mut() {
                match k.code {
                    KeyCode::Enter => {
                        let pat = prompt.take().unwrap_or_default();
                        if view.set_search(&pat).is_ok() {
                            view.jump_match(true);
                        }
                    }
                    KeyCode::Esc => prompt = None,
                    KeyCode::Backspace => {
                        p.pop();
                    }
                    KeyCode::Char(c) => p.push(c),
                    _ => {}
                }
                continue;
            }
            match k.code {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Char('w') => view.toggle_wrap(),
                KeyCode::Char('s') => view.autoscroll = !view.autoscroll,
                KeyCode::Char('/') => prompt = Some(String::new()),
                KeyCode::Char('n') => view.jump_match(true),
                KeyCode::Char('N') => view.jump_match(false),
                KeyCode::Up => view.scroll(-1, cols, body_h),
                KeyCode::Down => view.scroll(1, cols, body_h),
                KeyCode::PageUp => view.scroll(-(body_h as isize), cols, body_h),
                KeyCode::PageDown => view.scroll(body_h as isize, cols, body_h),
                KeyCode::Char('g') => {
                    view.autoscroll = false;
                    view.top = Anchor { seq: view.first_seq, sub_row: 0 };
                }
                KeyCode::Char('G') => view.autoscroll = true,
                _ => {}
            }
        }
    })();
    ratatui::restore();
    result.map_err(|e| e.context(io::Error::other("logview")))
}

fn main() -> Result<()> {
    if std::env::args().any(|a| a == "--bench") { bench() } else { interactive() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(view: &mut LogView, w: u16, h: u16) -> Buffer {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        view.render(Rect::new(0, 0, w, h), &mut buf);
        buf
    }

    fn row(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_owned()).collect::<String>().trim_end().to_owned()
    }

    #[test]
    fn wrap_couleurs_et_surlignage() {
        let mut v = LogView::new();
        v.push("\x1b[31mERROR\x1b[0m abcdefghij");
        v.push("court");
        v.set_search("cde").unwrap();
        let buf = draw(&mut v, 8, 4);
        // « ERROR abcdefghij » (16 colonnes) tient sur 2 rangées de 8, puis « court ».
        assert_eq!(row(&buf, 0), "ERROR ab");
        assert_eq!(row(&buf, 1), "cdefghij");
        assert_eq!(row(&buf, 2), "court");
        assert_eq!(buf[(0, 0)].fg, Color::Red, "la couleur ANSI est gardée");
        assert_eq!(buf[(6, 0)].fg, Color::Reset, "le reset ANSI est appliqué");
        assert_eq!(buf[(0, 1)].bg, Color::Yellow, "« cde » est surligné, même à cheval sur deux rangées");
        assert_eq!(buf[(3, 1)].bg, Color::Reset);
    }

    #[test]
    fn sans_wrap_la_ligne_est_coupee() {
        let mut v = LogView::new();
        v.wrap = false;
        v.push("0123456789");
        v.push("suite");
        let buf = draw(&mut v, 4, 3);
        assert_eq!(row(&buf, 0), "0123");
        assert_eq!(row(&buf, 1), "suit");
    }

    #[test]
    fn autoscroll_colle_au_bas_et_caracteres_larges() {
        let mut v = LogView::new();
        for i in 0..10 {
            v.push(&format!("l{i}"));
        }
        v.push("漢字漢字"); // 8 colonnes
        let buf = draw(&mut v, 4, 3);
        assert_eq!(row(&buf, 0), "l9");
        assert_eq!(row(&buf, 1).replace(' ', ""), "漢字");
        assert_eq!(row(&buf, 2).replace(' ', ""), "漢字");
    }
}
