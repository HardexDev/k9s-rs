//! Le panneau terminal (ADR-039) : une commande externe (stern, lnav…) lancée dans un
//! pseudo-terminal, dont l'écran est émulé (vt100) et dessiné à la place du tableau.
//!
//! Écart voulu, sans équivalent Go (le plus proche : un plugin `override: true` sur `l`, mais en
//! plein écran). En-tête, fil d'Ariane et menu restent ; toutes les touches vont à l'outil
//! ([`View::captures_input`]), y compris `:`, `/`, `?`, Échap et Ctrl-C. La vue se dépile quand
//! l'outil se termine (flash d'erreur si son code de sortie n'est pas 0 ; tué par Ctrl-C, ce
//! n'est pas un échec) ; quitter la vue autrement tue l'outil.
//!
//! Deux threads par panneau : l'un lit la sortie du pty et la donne à l'émulateur (puis réveille
//! la boucle), l'autre attend la fin du processus. Le rendu ne fait que dessiner l'écran de
//! l'émulateur ; il redimensionne aussi le pty quand la zone de la vue change (effet idempotent,
//! comme l'état de défilement gardé en `Cell` par les autres vues).

use std::cell::Cell;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::buffer::Buffer;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Widget};
use tui_term::vt100;
use tui_term::widget::PseudoTerminal;

use crate::action::MenuHint;
use crate::flash::FlashLevel;
use crate::key::Key;
use crate::theme::{Theme, color};
use crate::view::{Effect, KeyOutcome, View};

/// Nom de la vue dans le fil d'Ariane, le même que la vue native des logs.
pub const TERM_NAME: &str = "logs";

/// `strsignal(SIGINT)` dans la locale C, que `portable-pty` donne pour un enfant tué par Ctrl-C.
const SIGINT_NAME: &str = "Interrupt";

/// Taille du pty au lancement, avant le premier rendu qui le met à la taille de la vue.
const DEFAULT_SIZE: (u16, u16) = (24, 80);

/// Réveille la boucle de l'UI quand l'outil a écrit ou s'est terminé.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// L'émulateur partagé entre le thread de lecture et la vue.
pub type Screen = Arc<Mutex<vt100::Parser>>;

/// La commande d'un panneau terminal, prête à lancer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TermCommand {
    /// Le programme, chemin résolu dans le `PATH` de la session.
    pub program: String,
    /// Les arguments, variables substituées.
    pub args: Vec<String>,
    /// L'environnement complet de l'enfant (rien n'est hérité du processus).
    pub env: Vec<(String, String)>,
    /// Le dossier de travail ; `None` : le dossier personnel de l'environnement.
    pub cwd: Option<String>,
    /// La commande telle qu'écrite dans la config (`stern`), pour le titre et les messages.
    pub viewer: String,
    /// L'objet montré (`ns/nom`, `ns/pod (conteneur)`), pour le titre.
    pub target: String,
}

/// Ce que le panneau demande au processus ; le vrai est un pty ([`TermView::spawn`]), les
/// tests branchent un faux.
pub trait TermProcess {
    /// Envoie des octets à l'entrée du terminal.
    ///
    /// # Errors
    /// Écriture refusée (processus terminé).
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()>;
    /// Le terminal change de taille (`rows` lignes, `cols` colonnes).
    fn resize(&self, rows: u16, cols: u16);
    /// `None` tant que le processus tourne ; sinon `Ok` (code 0) ou la raison de l'échec.
    fn exit(&self) -> Option<Result<(), String>>;
    /// Tue le processus s'il tourne encore.
    fn kill(&mut self);
}

/// Fin du processus, posée par le thread qui l'attend.
type Status = Arc<Mutex<Option<Result<(), String>>>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Un processus dans un pseudo-terminal (`portable-pty`).
struct Pty {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    status: Status,
}

impl Pty {
    /// Lance `cmd` dans un pty de `size` ; sa sortie va dans `screen`.
    fn spawn(
        cmd: &TermCommand,
        size: (u16, u16),
        screen: &Screen,
        wake: Option<Wake>,
    ) -> Result<Self, String> {
        let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", cmd.viewer);
        let pair = native_pty_system()
            .openpty(pty_size(size))
            .map_err(|e| fail(&e))?;
        let mut b = CommandBuilder::new(&cmd.program);
        b.args(&cmd.args);
        b.env_clear();
        for (k, v) in &cmd.env {
            b.env(k, v);
        }
        if let Some(d) = &cmd.cwd {
            b.cwd(d);
        }
        let mut child = pair.slave.spawn_command(b).map_err(|e| fail(&e))?;
        // Seul l'enfant garde le côté esclave : sa fin ferme le pty.
        drop(pair.slave);
        let killer = child.clone_killer();
        let mut reader = pair.master.try_clone_reader().map_err(|e| fail(&e))?;
        let writer = pair.master.take_writer().map_err(|e| fail(&e))?;
        let status: Status = Arc::default();

        let (scr, w) = (Arc::clone(screen), wake.clone());
        std::thread::Builder::new()
            .name("k9s-term-read".to_owned())
            .spawn(move || {
                let mut buf = [0u8; 8192];
                // Fin de lecture : EOF, ou EIO quand plus personne ne tient le côté esclave.
                while let Ok(n @ 1..) = reader.read(&mut buf) {
                    lock(&scr).process(buf.get(..n).unwrap_or_default());
                    if let Some(w) = &w {
                        w();
                    }
                }
            })
            .map_err(|e| fail(&e))?;
        let st = Arc::clone(&status);
        std::thread::Builder::new()
            .name("k9s-term-wait".to_owned())
            .spawn(move || {
                let res = match child.wait() {
                    // Ctrl-C est la façon normale de quitter stern : pas un échec.
                    Ok(s) if s.success() || s.signal() == Some(SIGINT_NAME) => Ok(()),
                    Ok(s) => Err(match s.signal() {
                        Some(sig) => format!("killed by signal {sig:?}"),
                        None => format!("exit status {}", s.exit_code()),
                    }),
                    Err(e) => Err(e.to_string()),
                };
                *lock(&st) = Some(res);
                if let Some(w) = &wake {
                    w();
                }
            })
            .map_err(|e| fail(&e))?;
        Ok(Self {
            master: pair.master,
            writer,
            killer,
            status,
        })
    }
}

fn pty_size((rows, cols): (u16, u16)) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

impl TermProcess for Pty {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.writer.write_all(bytes)?;
        self.writer.flush()
    }

    fn resize(&self, rows: u16, cols: u16) {
        if let Err(e) = self.master.resize(pty_size((rows, cols))) {
            tracing::warn!(error = %e, "Terminal resize failed");
        }
    }

    fn exit(&self) -> Option<Result<(), String>> {
        lock(&self.status).clone()
    }

    fn kill(&mut self) {
        // Jamais après la fin : le pid a pu être repris.
        if lock(&self.status).is_none() {
            // SIGHUP ; puis la fermeture du maître raccroche le reste de la session.
            let _ = self.killer.kill();
        }
    }
}

/// `Key` en octets de terminal (xterm). `app_cursor` : mode curseur applicatif (DECCKM) demandé
/// par l'outil, flèches et Début/Fin en `ESC O x`. `None` : touche sans équivalent.
#[must_use]
pub fn encode_key(k: Key, app_cursor: bool) -> Option<Vec<u8>> {
    let csi = |s: &str| format!("\x1b[{s}").into_bytes();
    let cursor = |c: char| {
        if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let bb = match k {
        Key::Char(c) => c.to_string().into_bytes(),
        Key::Ctrl(c) => vec![match c {
            'a'..='z' => u8::try_from(u32::from(c) - u32::from('a') + 1).ok()?,
            ' ' => 0,
            '\\' => 0x1c,
            ']' => 0x1d,
            '^' => 0x1e,
            '_' => 0x1f,
            _ => return None,
        }],
        Key::Alt(c) => {
            let mut bb = vec![0x1b];
            bb.extend(c.to_string().into_bytes());
            bb
        }
        Key::Enter => vec![b'\r'],
        Key::Tab => vec![b'\t'],
        Key::BackTab => csi("Z"),
        Key::Esc => vec![0x1b],
        Key::Backspace => vec![0x7f],
        Key::Delete => csi("3~"),
        Key::Insert => csi("2~"),
        Key::Up => cursor('A'),
        Key::Down => cursor('B'),
        Key::Right => cursor('C'),
        Key::Left => cursor('D'),
        Key::Home => cursor('H'),
        Key::End => cursor('F'),
        Key::ShiftRight => csi("1;2C"),
        Key::ShiftLeft => csi("1;2D"),
        Key::PgUp => csi("5~"),
        Key::PgDn => csi("6~"),
        Key::F(n @ 1..=4) => {
            let c = char::from(b'P' + (n - 1));
            format!("\x1bO{c}").into_bytes()
        }
        Key::F(n) => csi(match n {
            5 => "15~",
            6 => "17~",
            7 => "18~",
            8 => "19~",
            9 => "20~",
            10 => "21~",
            11 => "23~",
            12 => "24~",
            _ => return None,
        }),
    };
    Some(bb)
}

/// La vue du panneau terminal.
pub struct TermView {
    viewer: String,
    target: String,
    screen: Screen,
    process: Box<dyn TermProcess>,
    /// Taille appliquée au pty et à l'émulateur `(lignes, colonnes)`.
    size: Cell<(u16, u16)>,
    /// La fin a été vue (la vue a demandé à être dépilée).
    done: bool,
}

impl std::fmt::Debug for TermView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TermView")
            .field("viewer", &self.viewer)
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

impl TermView {
    /// Lance `cmd` dans un pseudo-terminal ; `wake` réveille la boucle à chaque sortie et à la
    /// fin du processus (sans lui, l'écran suit au rythme des ticks).
    ///
    /// # Errors
    /// Pty ou processus impossible à créer.
    pub fn spawn(cmd: &TermCommand, wake: Option<Wake>) -> Result<Self, String> {
        let screen: Screen = Arc::new(Mutex::new(vt100::Parser::new(
            DEFAULT_SIZE.0,
            DEFAULT_SIZE.1,
            0,
        )));
        let pty = Pty::spawn(cmd, DEFAULT_SIZE, &screen, wake)?;
        Ok(Self::with_process(cmd, screen, Box::new(pty)))
    }

    /// Un panneau sur un processus déjà lancé, qui écrit dans `screen`.
    #[must_use]
    pub fn with_process(cmd: &TermCommand, screen: Screen, process: Box<dyn TermProcess>) -> Self {
        let size = lock(&screen).screen().size();
        Self {
            viewer: cmd.viewer.clone(),
            target: cmd.target.clone(),
            screen,
            process,
            size: Cell::new(size),
            done: false,
        }
    }

    /// Le texte de l'écran émulé.
    #[must_use]
    pub fn contents(&self) -> String {
        lock(&self.screen).screen().contents()
    }

    /// Le processus s'est terminé.
    #[must_use]
    pub fn finished(&self) -> bool {
        self.process.exit().is_some()
    }

    fn title_line(&self, theme: &Theme) -> Line<'static> {
        let t = &theme.styles.k9s.frame.title;
        let base = Style::new().fg(color(&t.fg_color)).bg(color(&t.bg_color));
        let bold = base.add_modifier(Modifier::BOLD);
        Line::from(vec![
            Span::styled(format!(" {TERM_NAME} "), bold),
            Span::styled(
                format!("<{}>", self.viewer),
                bold.fg(color(&t.highlight_color)),
            ),
            Span::styled(format!(" {} ", self.target), bold),
        ])
    }
}

impl Drop for TermView {
    fn drop(&mut self) {
        self.process.kill();
    }
}

impl View for TermView {
    fn name(&self) -> &str {
        TERM_NAME
    }

    fn title(&self) -> String {
        format!("{TERM_NAME} <{}> {}", self.viewer, self.target)
    }

    fn hints(&self) -> Vec<MenuHint> {
        Vec::new()
    }

    fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let k = &theme.styles.k9s;
        let block = Block::bordered()
            .border_style(
                Style::new()
                    .fg(color(&k.frame.border.focus_color))
                    .add_modifier(Modifier::BOLD),
            )
            .title(self.title_line(theme))
            .title_alignment(Alignment::Center)
            .style(theme.base());
        let inner = block.inner(area);
        block.render(area, buf);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let mut parser = lock(&self.screen);
        let want = (inner.height, inner.width);
        if self.size.replace(want) != want {
            parser.screen_mut().set_size(want.0, want.1);
            self.process.resize(want.0, want.1);
        }
        PseudoTerminal::new(parser.screen()).render(inner, buf);
    }

    fn handle_key(&mut self, key: Key) -> KeyOutcome {
        let app_cursor = lock(&self.screen).screen().application_cursor();
        if let Some(bb) = encode_key(key, app_cursor)
            && let Err(e) = self.process.write(&bb)
        {
            tracing::debug!(error = %e, "Terminal write failed");
        }
        KeyOutcome::handled()
    }

    fn tick(&mut self, _now: std::time::Instant) -> Vec<Effect> {
        if self.done {
            return Vec::new();
        }
        let Some(res) = self.process.exit() else {
            return Vec::new();
        };
        self.done = true;
        let mut fx = vec![Effect::Pop];
        if let Err(e) = res {
            fx.push(Effect::Flash(
                FlashLevel::Err,
                format!("Log viewer {} failed: {e}", self.viewer),
            ));
        }
        fx
    }

    fn captures_input(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
