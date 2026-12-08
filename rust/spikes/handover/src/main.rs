//! Spike S4 (jetable) : rendre le terminal à un processus enfant (`kubectl exec -it …`) puis le
//! reprendre, comme `run()` dans `internal/view/exec.go` (Suspend / Resume de tview).
//!
//! Le piège : dans une app à la Elm, les touches sont lues par un thread dédié. S'il continue de
//! lire pendant que l'enfant tourne, il vole des touches à l'enfant. Ici le thread de lecture est
//! mis en pause, avec accusé de réception, avant de rendre le terminal.
//!
//! Usage : handover [--] <commande> [args...]
//!         ex. handover kubectl exec -it -n <ns> <pod> -- sh
//!         `e` lance la commande, `q` quitte.

use std::{
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::{
    layout::{Constraint, Layout},
    text::Line,
    widgets::{Block, Borders, Paragraph},
};

/// Ordres envoyés au thread de lecture des touches.
enum InputCtl {
    /// S'arrêter de lire et confirmer sur le canal fourni.
    Pause(Sender<()>),
    Resume,
}

/// Le thread de lecture : `poll` court, puis `read`. En pause, il ne touche plus au terminal.
fn spawn_input(events: Sender<Event>, ctl: Receiver<InputCtl>) {
    thread::spawn(move || {
        let mut paused = false;
        loop {
            if paused {
                match ctl.recv() {
                    Ok(InputCtl::Resume) => paused = false,
                    Ok(InputCtl::Pause(ack)) => {
                        let _ = ack.send(());
                    }
                    Err(_) => return,
                }
                continue;
            }
            match ctl.try_recv() {
                Ok(InputCtl::Pause(ack)) => {
                    // On est hors de `poll` et de `read` : plus aucune lecture jusqu'au Resume.
                    paused = true;
                    let _ = ack.send(());
                    continue;
                }
                Ok(InputCtl::Resume) => {}
                Err(mpsc::TryRecvError::Disconnected) => return,
                Err(mpsc::TryRecvError::Empty) => {}
            }
            match event::poll(Duration::from_millis(50)) {
                Ok(true) => match event::read() {
                    Ok(ev) => {
                        if events.send(ev).is_err() {
                            return;
                        }
                    }
                    Err(_) => return,
                },
                Ok(false) => {}
                Err(_) => return,
            }
        }
    });
}

/// Rend le terminal, lance la commande, reprend le terminal. Renvoie le code de sortie.
fn hand_over(
    terminal: &mut ratatui::DefaultTerminal,
    cmd: &[String],
    ctl: &Sender<InputCtl>,
    events: &Receiver<Event>,
) -> Result<String> {
    // 1. Le thread de lecture s'arrête, et on attend qu'il le confirme.
    let (ack_tx, ack_rx) = mpsc::channel();
    ctl.send(InputCtl::Pause(ack_tx))?;
    ack_rx.recv_timeout(Duration::from_secs(1)).context("le thread de lecture n'a pas confirmé la pause")?;
    // Les touches déjà lues mais pas traitées appartiennent à l'app, pas à l'enfant : on les jette.
    while events.try_recv().is_ok() {}

    // 2. Mode normal du terminal (sortie de l'alt screen, raw mode coupé, curseur visible).
    ratatui::restore();

    // 3. Ctrl-C pendant l'enfant : SIGINT part à tout le groupe de premier plan, donc à nous aussi.
    //    Un handler (et non SIG_IGN, qui serait hérité par l'enfant) nous garde en vie.
    let got_sigint = Arc::new(AtomicBool::new(false));
    let sig = signal_hook::flag::register(signal_hook::consts::SIGINT, got_sigint.clone())?;
    let status = Command::new(&cmd[0]).args(&cmd[1..]).status();
    signal_hook::low_level::unregister(sig);

    // 4. Reprise : alt screen, raw mode, écran effacé (fait par `init` + le prochain draw complet).
    //    Pas de `terminal.clear()` : il interroge la position du curseur (`ESC[6n`) et échoue si
    //    personne ne répond. Un effacement brut suffit, et le nouveau Terminal redessine tout.
    *terminal = ratatui::init();
    let cleared = crossterm::execute!(std::io::stdout(), crossterm::terminal::Clear(crossterm::terminal::ClearType::All));
    // Le thread de lecture repart quoi qu'il arrive, sinon l'app est sourde.
    ctl.send(InputCtl::Resume)?;
    cleared?;

    let status = status.with_context(|| format!("lancement de {}", cmd[0]))?;
    Ok(format!(
        "{status}{}",
        if got_sigint.load(Ordering::Relaxed) { " · SIGINT reçu et ignoré par l'app" } else { "" }
    ))
}

fn main() -> Result<()> {
    // Seul un `--` en tête sépare nos arguments de la commande : ceux de la commande restent intacts
    // (`kubectl exec … -- sh` en a besoin).
    let mut cmd: Vec<String> = std::env::args().skip(1).collect();
    if cmd.first().is_some_and(|a| a == "--") {
        cmd.remove(0);
    }
    if cmd.is_empty() {
        cmd = vec!["sh".into()];
    }

    let (ev_tx, ev_rx) = mpsc::channel();
    let (ctl_tx, ctl_rx) = mpsc::channel();
    let mut terminal = ratatui::init();
    spawn_input(ev_tx, ctl_rx);

    let mut log: Vec<String> = vec![format!("commande : {}", cmd.join(" "))];
    let mut keys = String::new();
    let result: Result<()> = (|| {
        loop {
            terminal.draw(|f| {
                let [main, help] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
                let mut lines: Vec<Line> = log.iter().map(|l| Line::raw(l.as_str())).collect();
                lines.push(Line::raw(format!("touches reçues par l'app : {keys}")));
                f.render_widget(Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" handover ")), main);
                f.render_widget(Paragraph::new("e lancer la commande · q quitter"), help);
            })?;
            let Ok(ev) = ev_rx.recv_timeout(Duration::from_millis(250)) else { continue };
            let Event::Key(k) = ev else { continue };
            if k.kind != KeyEventKind::Press {
                continue;
            }
            match k.code {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Char('e') => {
                    let res = hand_over(&mut terminal, &cmd, &ctl_tx, &ev_rx);
                    log.push(match res {
                        Ok(s) => format!("retour de l'enfant : {s}"),
                        Err(e) => format!("échec : {e:#}"),
                    });
                }
                KeyCode::Char(c) => keys.push(c),
                _ => {}
            }
        }
    })();
    ratatui::restore();
    result
}
