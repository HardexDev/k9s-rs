//! La vue des logs (`view/log.go`, `view/logger.go`, `view/log_indicator.go`, `model/log.go`).
//!
//! Le modèle garde les items reçus (borné par `logger.buffer`) ; le widget [`LogPane`] garde les
//! lignes affichées, filtrées par `/`. Les flux viennent d'une [`LogSource`] : un par conteneur,
//! arrêtés quand la vue quitte la pile (les lâcher les arrête). Les événements arrivent dans une
//! [`Inbox`] lue à chaque `Msg::Tick`.
//!
//! Touches portées : `0`-`6` (tail, head, 1m, 5m, 15m, 30m, 1h), `C` effacer, `m` marque, `s`
//! défilement auto, `L` colonnes figées, `f` plein écran, `t` horodatage, `w` retour à la
//! ligne, `a` tous les conteneurs (pod à conteneur par défaut), Ctrl-S sauvegarde, `/` filtre,
//! Entrée (ligne vide), Échap/`q`, déplacements de tview. Non porté : `c` (copie).
//!
//! Écarts voulus avec le Go :
//! - un filtre s'applique à chaque frappe et sur tout le buffer (Go : à la validation, sur les
//!   `tail` dernières lignes du modèle) ; il porte sur le texte affiché, sans balises tview ; le
//!   flou garde l'ordre chronologique (Go trie par score) ;
//! - sans défilement automatique, les lignes continuent d'arriver sous une vue figée (Go ne les
//!   affiche plus) ;
//! - une vue empilée par-dessus (aide) n'arrête pas les flux (Go les arrête puis les relance) ;
//! - Ctrl-S écrit dans le dossier des screen dumps : écriture demandée par l'utilisateur, hors
//!   de la config k9s, donc permise malgré ADR-025.

pub mod item;
pub mod options;
pub mod pane;
pub mod source;

use std::collections::VecDeque;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use k9s_config::k9s::Logger;
use k9s_config::paths::{ensure_full_path, sanitize_file_name};
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Widget};

pub use item::LogItem;
pub use options::{Containers, LogOptions, LogParams, LogRequest, LogTarget, pod_streams};
pub use pane::{LogLine, LogPane, Matcher};
pub use source::{Inbox, LogEvent, LogSource, Streams};

use crate::action::{KeyAction, KeyActions, MenuHint};
use crate::flash::FlashLevel;
use crate::key::Key;
use crate::theme::{Theme, color, named};
use crate::view::{Effect, KeyOutcome, View};

/// `logTitle` : nom de la vue dans le fil d'Ariane.
pub const LOG_TITLE: &str = "logs";
/// `logMessage`.
const WAITING: &str = "Waiting for logs...";
/// `color.Highlight(…, 209)` : couleur 256 des correspondances du filtre.
const HIGHLIGHT: Color = Color::Indexed(209);
/// `spacer` de l'indicateur.
const SPACER: &str = "     ";

/// Ce que la vue lit de la config k9s à l'ouverture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogSettings {
    /// `k9s.logger`.
    pub logger: Logger,
    /// `k9s.ui.defaultsToFullScreen`.
    pub full_screen: bool,
    /// Dossier des screen dumps du contexte (`ContextScreenDumpDir`).
    pub dumps_dir: String,
}

impl Default for LogSettings {
    fn default() -> Self {
        Self {
            logger: Logger::new(),
            full_screen: false,
            dumps_dir: String::new(),
        }
    }
}

/// Les actions clavier de la vue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    /// `sinceCmd` : `-1` tail, `0` head, sinon des secondes.
    Since(i64),
    Reset,
    Newline,
    Clear,
    Mark,
    AutoScroll,
    ColumnLock,
    FullScreen,
    Timestamp,
    Wrap,
    Save,
    AllContainers,
}

fn log_actions(has_default: bool) -> KeyActions<Act> {
    let since = |d: &str, n| KeyAction::new(d, Act::Since(n), true);
    let mut aa: KeyActions<Act> = [
        (Key::Char('0'), since("tail", -1)),
        (Key::Char('1'), since("head", 0)),
        (Key::Char('2'), since("1m", 60)),
        (Key::Char('3'), since("5m", 5 * 60)),
        (Key::Char('4'), since("15m", 15 * 60)),
        (Key::Char('5'), since("30m", 30 * 60)),
        (Key::Char('6'), since("1h", 60 * 60)),
        (Key::Enter, KeyAction::shared("Filter", Act::Newline, false)),
        (Key::Esc, KeyAction::new("Back", Act::Reset, false)),
        (Key::Char('q'), KeyAction::new("Back", Act::Reset, false)),
        (Key::Char('C'), KeyAction::new("Clear", Act::Clear, true)),
        (Key::Char('m'), KeyAction::new("Mark", Act::Mark, true)),
        (
            Key::Char('s'),
            KeyAction::new("Toggle AutoScroll", Act::AutoScroll, true),
        ),
        (
            Key::Char('L'),
            KeyAction::new("Toggle ColumnLock", Act::ColumnLock, true),
        ),
        (
            Key::Char('f'),
            KeyAction::new("Toggle FullScreen", Act::FullScreen, true),
        ),
        (
            Key::Char('t'),
            KeyAction::new("Toggle Timestamp", Act::Timestamp, true),
        ),
        (
            Key::Char('w'),
            KeyAction::new("Toggle Wrap", Act::Wrap, true),
        ),
        (Key::Ctrl('s'), KeyAction::new("Save", Act::Save, true)),
    ]
    .into_iter()
    .collect();
    if has_default {
        aa.add(
            Key::Char('a'),
            KeyAction::new("Toggle AllContainers", Act::AllContainers, true),
        );
    }
    aa
}

/// Heure RFC 3339 pour les lignes d'erreur.
fn now_rfc3339() -> String {
    jiff::Timestamp::now().to_string()
}

/// La vue des logs.
pub struct LogView {
    source: Rc<dyn LogSource>,
    req: LogRequest,
    settings: LogSettings,
    /// Le modèle : les items reçus, numérotés.
    items: VecDeque<(u64, LogItem)>,
    next_seq: u64,
    pane: LogPane,
    filter: String,
    matcher: Matcher,
    autoscroll: bool,
    column_lock: bool,
    full_screen: bool,
    /// `AllContainers` affiché dans l'indicateur (pod à conteneur par défaut).
    show_all_toggle: bool,
    all_containers: bool,
    waiting: bool,
    inbox: Inbox,
    streams: Option<Streams>,
    actions: KeyActions<Act>,
}

impl std::fmt::Debug for LogView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogView")
            .field("req", &self.req)
            .finish_non_exhaustive()
    }
}

impl LogView {
    /// `NewLog` + `Init` : la config du logger s'applique aux options (`Configure`).
    #[must_use]
    pub fn new(mut req: LogRequest, settings: LogSettings, source: Rc<dyn LogSource>) -> Self {
        let lg = &settings.logger;
        req.opts.lines = lg.tail_count;
        req.opts.since_seconds = lg.since_seconds;
        req.opts.show_timestamp = lg.show_time;
        let has_default = !req.opts.default_container.is_empty();
        let cap = usize::try_from(lg.buffer_size).unwrap_or(1).max(1);
        Self {
            source,
            pane: LogPane::new(cap, lg.text_wrap),
            items: VecDeque::new(),
            next_seq: 0,
            filter: String::new(),
            matcher: Matcher::All,
            autoscroll: !lg.disable_autoscroll,
            column_lock: lg.column_lock,
            full_screen: settings.full_screen,
            show_all_toggle: has_default,
            all_containers: !has_default,
            waiting: true,
            inbox: Inbox::new(cap),
            streams: None,
            actions: log_actions(has_default),
            req,
            settings,
        }
    }

    /// La demande courante (options à jour).
    #[must_use]
    pub const fn request(&self) -> &LogRequest {
        &self.req
    }

    /// Le widget.
    #[must_use]
    pub const fn pane(&self) -> &LogPane {
        &self.pane
    }

    fn cap(&self) -> usize {
        usize::try_from(self.settings.logger.buffer_size)
            .unwrap_or(1)
            .max(1)
    }

    /// `Restart` : arrête les flux, vide, relance avec les options courantes.
    fn restart(&mut self) {
        self.streams = None;
        self.clear();
        self.waiting = true;
        self.inbox = Inbox::new(self.cap());
        self.streams = Some(self.source.tail(&self.req, self.inbox.clone()));
    }

    /// `Clear` : modèle et widget vidés, les flux continuent.
    fn clear(&mut self) {
        self.items.clear();
        self.pane.clear();
    }

    fn seq(&mut self) -> u64 {
        let s = self.next_seq;
        self.next_seq += 1;
        s
    }

    /// Une ligne propre à la vue (marque, erreur) : elle disparaît au prochain rendu complet.
    fn push_local(&mut self, spans: Vec<Span<'static>>) {
        let seq = self.seq();
        self.pane.push(LogLine::new(seq, spans));
        self.follow();
    }

    /// `Flush` : suit la fin si le défilement automatique est actif.
    fn follow(&mut self) {
        if self.autoscroll {
            self.pane.scroll_to_end(self.column_lock);
        }
    }

    /// `Append` + `Flush` d'une ligne.
    fn ingest(&mut self, item: LogItem) {
        if item.is_empty() {
            return;
        }
        let seq = self.seq();
        let line = LogLine::new(seq, item.render(self.req.opts.show_timestamp));
        if self.items.len() >= self.cap() {
            self.items.pop_front();
        }
        self.items.push_back((seq, item));
        if self.matcher.accepts(line.plain()) {
            self.pane.push(line);
        }
    }

    /// `Refresh` : réaffiche tout le modèle (horodatage, filtre).
    fn rebuild(&mut self) {
        self.pane.clear();
        let show = self.req.opts.show_timestamp;
        for (seq, item) in &self.items {
            let line = LogLine::new(*seq, item.render(show));
            if self.matcher.accepts(line.plain()) {
                self.pane.push(line);
            }
        }
        self.follow();
    }

    fn apply_filter(&mut self, q: &str) {
        q.clone_into(&mut self.filter);
        self.matcher = Matcher::new(q);
        self.rebuild();
    }

    /// Lit les événements arrivés.
    fn pump(&mut self) -> Vec<Effect> {
        let mut fx = Vec::new();
        let mut got = false;
        for ev in self.inbox.drain() {
            match ev {
                LogEvent::Line(item) => {
                    got |= !item.is_empty();
                    self.ingest(item);
                }
                LogEvent::Failed(e) => {
                    self.waiting = false;
                    let style = Style::new().fg(Color::Red);
                    self.push_local(vec![Span::styled(e.clone(), style)]);
                    fx.push(Effect::Flash(FlashLevel::Err, e));
                }
            }
        }
        if got {
            self.waiting = false;
            self.follow();
        }
        fx
    }

    /// Le libellé de l'historique demandé (`updateTitle`).
    fn since_label(&self) -> String {
        let o = &self.req.opts;
        if o.head {
            return "head".to_owned();
        }
        match o.since_seconds {
            s if s >= 60 * 60 => format!("{}h", s / (60 * 60)),
            s if s > 0 => format!("{}m", s / 60),
            _ => "tail".to_owned(),
        }
    }

    /// Le titre (`updateTitle`).
    #[must_use]
    pub fn title_line(&self, theme: &Theme) -> Line<'static> {
        let t = &theme.styles.k9s.frame.title;
        let base = Style::new().fg(color(&t.fg_color)).bg(color(&t.bg_color));
        let hilite = base.fg(color(&t.highlight_color));
        let o = &self.req.opts;
        let name = if o.previous {
            " Previous Logs"
        } else {
            " Logs"
        };
        let mut ss = vec![
            Span::styled(name, base),
            Span::styled("(", base),
            Span::styled(o.path.clone(), hilite),
        ];
        if !o.container.is_empty() {
            ss.push(Span::styled(":", hilite));
            ss.push(Span::styled(
                o.container.clone(),
                hilite.add_modifier(Modifier::BOLD),
            ));
        }
        ss.push(Span::styled(")[", base));
        ss.push(Span::styled(
            self.since_label(),
            base.fg(named("green")).add_modifier(Modifier::BOLD),
        ));
        ss.push(Span::styled("] ", base));
        if !self.filter.is_empty() {
            ss.push(Span::styled("<", base));
            ss.push(Span::styled(
                format!("/{}", self.filter),
                base.fg(color(&t.filter_color))
                    .add_modifier(Modifier::REVERSED),
            ));
            ss.push(Span::styled("> ", base));
        }
        Line::from(ss)
    }

    /// L'indicateur (`LogIndicator.Refresh`).
    #[must_use]
    pub fn indicator_line(&self, theme: &Theme) -> Line<'static> {
        let ind = &theme.styles.k9s.views.log.indicator;
        let base = Style::new()
            .fg(color(&ind.fg_color))
            .bg(color(&ind.bg_color));
        let bold = base.add_modifier(Modifier::BOLD);
        let mut ss = Vec::new();
        let mut toggle = |name: &str, on: bool, spacer: &str| {
            ss.push(Span::styled(format!("{name}:"), bold));
            if on {
                ss.push(Span::styled("On", bold.fg(color(&ind.toggle_on_color))));
                ss.push(Span::styled(format!(" {spacer}"), base));
            } else {
                ss.push(Span::styled(
                    "Off",
                    base.fg(color(&ind.toggle_off_color))
                        .add_modifier(Modifier::DIM),
                ));
                ss.push(Span::styled(spacer.to_owned(), base));
            }
        };
        if self.show_all_toggle {
            toggle("AllContainers", self.all_containers, SPACER);
        }
        toggle("Autoscroll", self.autoscroll, SPACER);
        toggle("ColumnLock", self.column_lock, SPACER);
        toggle("FullScreen", self.full_screen, SPACER);
        toggle("Timestamps", self.req.opts.show_timestamp, SPACER);
        toggle("Wrap", self.pane.wrap(), "");
        Line::from(ss).alignment(Alignment::Center).style(base)
    }

    /// Le texte affiché, une ligne par ligne du widget (`GetText(true)`).
    #[must_use]
    pub fn text(&self) -> String {
        let mut s = String::new();
        for l in self.pane.lines() {
            s.push_str(l.plain());
            s.push('\n');
        }
        s
    }

    /// `SaveCmd` / `saveData`.
    fn save(&self) -> Effect {
        match self.save_to(&self.settings.dumps_dir) {
            Ok(p) => Effect::Flash(FlashLevel::Info, format!("Log {p} saved successfully!")),
            Err(e) => Effect::Flash(FlashLevel::Err, e.to_string()),
        }
    }

    fn save_to(&self, dir: &str) -> std::io::Result<String> {
        ensure_full_path(dir, 0o744)?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = sanitize_file_name(&format!("{}-{nanos}.log", self.req.opts.path));
        let path = Path::new(dir).join(name);
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?;
        f.write_all(self.text().as_bytes())?;
        Ok(path.to_string_lossy().into_owned())
    }

    fn act(&mut self, a: Act) -> Vec<Effect> {
        match a {
            Act::Since(n) => {
                if n == 0 {
                    self.req.opts.head = true;
                } else {
                    self.req.opts.since_seconds = n;
                    self.req.opts.head = false;
                }
                self.restart();
                self.pane.scroll_to_end(false);
            }
            Act::Reset => {
                if self.filter.is_empty() {
                    return vec![Effect::Pop];
                }
                self.apply_filter("");
            }
            Act::Newline => self.push_local(Vec::new()),
            Act::Clear => self.clear(),
            Act::Mark => {
                let style = Style::new().add_modifier(Modifier::BOLD);
                let dashes = "-".repeat(self.pane.width());
                self.push_local(vec![Span::styled(dashes, style)]);
                self.pane.scroll_to_end(self.column_lock);
            }
            Act::AutoScroll => {
                self.autoscroll = !self.autoscroll;
                if self.autoscroll {
                    self.pane.scroll_to_end(self.column_lock);
                } else {
                    self.pane.freeze();
                }
            }
            Act::ColumnLock => self.column_lock = !self.column_lock,
            Act::FullScreen => self.full_screen = !self.full_screen,
            Act::Timestamp => {
                self.req.opts.show_timestamp = !self.req.opts.show_timestamp;
                self.rebuild();
            }
            Act::Wrap => {
                let w = !self.pane.wrap();
                self.pane.set_wrap(w);
            }
            Act::Save => return vec![self.save()],
            Act::AllContainers => {
                self.all_containers = !self.all_containers;
                self.req.opts.toggle_all_containers();
                self.restart();
            }
        }
        Vec::new()
    }

    /// Les déplacements du `TextView` de tview.
    fn navigate(&mut self, key: Key) -> bool {
        let page = isize::try_from(self.pane.page()).unwrap_or(isize::MAX);
        match key {
            Key::Char('g') | Key::Home => self.pane.home(),
            Key::Char('G') | Key::End => self.pane.scroll_to_end(false),
            Key::Char('j') | Key::Down => self.pane.scroll(1),
            Key::Char('k') | Key::Up | Key::Ctrl('y') => self.pane.scroll(-1),
            Key::Char('h') | Key::Left => self.pane.shift_column(-1),
            Key::Char('l') | Key::Right => self.pane.shift_column(1),
            Key::PgDn => self.pane.scroll(page),
            Key::PgUp => self.pane.scroll(-page),
            Key::Ctrl('f') => self.pane.scroll(page - 1),
            Key::Ctrl('b') => self.pane.scroll(1 - page),
            Key::Ctrl('d') => self.pane.scroll(page / 2),
            Key::Ctrl('u') => self.pane.scroll(-(page / 2)),
            _ => return false,
        }
        true
    }
}

impl View for LogView {
    fn name(&self) -> &str {
        LOG_TITLE
    }

    fn title(&self) -> String {
        self.title_line(&Theme::stock())
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect()
    }

    fn hints(&self) -> Vec<MenuHint> {
        self.actions.hints()
    }

    fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let k = &theme.styles.k9s;
        let log = Style::new()
            .fg(color(&k.views.log.fg_color))
            .bg(color(&k.views.log.bg_color));
        let inner = if self.full_screen {
            buf.set_style(area, log);
            area
        } else {
            let block = Block::bordered()
                .border_style(
                    Style::new()
                        .fg(color(&k.frame.border.focus_color))
                        .add_modifier(Modifier::BOLD),
                )
                .title(self.title_line(theme))
                .title_alignment(Alignment::Center)
                .style(log);
            let inner = block.inner(area);
            block.render(area, buf);
            inner
        };
        if inner.height == 0 {
            return;
        }
        let ind = Rect { height: 1, ..inner };
        Paragraph::new(self.indicator_line(theme)).render(ind, buf);
        let mut body = Rect {
            y: inner.y + 1,
            height: inner.height - 1,
            ..inner
        };
        if !self.full_screen {
            body = crate::widgets::pad_x(body);
        }
        let hl = Style::new().fg(HIGHLIGHT);
        self.pane.render(body, buf, log, &self.matcher, hl);
        if self.waiting && self.pane.is_empty() {
            let style = log.fg(named("orange")).add_modifier(Modifier::DIM);
            buf.set_string(body.x, body.y, WAITING, style);
        }
    }

    fn handle_key(&mut self, key: Key) -> KeyOutcome {
        if let Some(a) = self.actions.get(key).map(|a| a.action) {
            return KeyOutcome::Handled(self.act(a));
        }
        if self.navigate(key) {
            return KeyOutcome::handled();
        }
        KeyOutcome::Ignored
    }

    fn filterable(&self) -> bool {
        true
    }

    fn set_filter(&mut self, filter: &str) {
        if filter != self.filter {
            self.apply_filter(filter);
        }
    }

    fn start(&mut self) {
        if self.streams.is_none() {
            self.restart();
        }
    }

    fn full_screen(&self) -> bool {
        self.full_screen
    }

    fn tick(&mut self, _now: Instant) -> Vec<Effect> {
        self.pump()
    }
}

/// Une erreur de flux comme item (`ToErrLogItem`), horodatée maintenant.
#[must_use]
pub fn error_item(opts: &LogOptions, err: &str) -> LogItem {
    opts.to_err_item(err, &now_rfc3339())
}

#[cfg(test)]
mod tests;
