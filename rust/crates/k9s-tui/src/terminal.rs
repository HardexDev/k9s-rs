//! Clavier et terminal (ADR-015) : thread de lecture pausable avec accusé de réception, et
//! passage du terminal à un processus enfant (`kubectl exec -it`, `$SHELL`…).
//!
//! Port réutilisable du spike S4 (`rust/spikes/handover`). Ordre de [`hand_over`] :
//! pause du thread (avec accusé), purge des touches en attente, `ratatui::restore`, handler
//! SIGINT temporaire (jamais `SIG_IGN`, qui serait hérité par l'enfant), enfant, retour en mode
//! brut et écran alternatif, effacement brut par crossterm (pas `terminal.clear()`, qui
//! interroge la position du curseur), reprise du thread **dans tous les cas**.

use std::io::{self, Stdout};
use std::process::{Command, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossterm::event::{self, Event};
use crossterm::terminal::{Clear, ClearType, EnterAlternateScreen};
use ratatui::backend::CrosstermBackend;
use ratatui::{DefaultTerminal, Terminal};

/// Attente maximale d'une lecture du clavier : borne aussi le délai de la pause.
pub const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Délai maximal de l'accusé de pause.
pub const PAUSE_TIMEOUT: Duration = Duration::from_secs(1);

/// Source d'événements du terminal ; abstraite pour tester le protocole de pause sans terminal.
pub trait EventSource: Send + 'static {
    /// Un événement est-il disponible avant `timeout` ?
    ///
    /// # Errors
    /// Erreur d'entrée/sortie du terminal.
    fn poll(&mut self, timeout: Duration) -> io::Result<bool>;

    /// Lit l'événement disponible.
    ///
    /// # Errors
    /// Erreur d'entrée/sortie du terminal.
    fn read(&mut self) -> io::Result<Event>;
}

/// Le vrai terminal, via crossterm.
#[derive(Debug, Clone, Copy, Default)]
pub struct CrosstermEvents;

impl EventSource for CrosstermEvents {
    fn poll(&mut self, timeout: Duration) -> io::Result<bool> {
        event::poll(timeout)
    }

    fn read(&mut self) -> io::Result<Event> {
        event::read()
    }
}

/// Ordres envoyés au thread de lecture.
enum Ctl {
    /// S'arrêter de lire et confirmer.
    Pause(Sender<()>),
    /// Reprendre la lecture.
    Resume,
}

/// Erreurs du clavier et du passage de main.
#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    /// Le thread de lecture n'a pas confirmé la pause : rien n'est lancé.
    #[error("le thread de lecture du clavier n'a pas confirmé la pause")]
    PauseTimeout,
    /// Le thread de lecture est arrêté.
    #[error("le thread de lecture du clavier est arrêté")]
    InputGone,
    /// Terminal (mode brut, écran alternatif).
    #[error("terminal : {0}")]
    Terminal(#[source] io::Error),
    /// Handler SIGINT.
    #[error("handler SIGINT : {0}")]
    Signal(#[source] io::Error),
    /// Lancement de l'enfant.
    #[error("lancement de {program} : {source}")]
    Spawn {
        /// Programme.
        program: String,
        /// Cause.
        #[source]
        source: io::Error,
    },
}

/// Le thread de lecture du clavier.
#[derive(Debug)]
pub struct Input {
    ctl: Sender<Ctl>,
    handle: JoinHandle<()>,
}

impl Input {
    /// Lance le thread : chaque événement passe par `map` et part sur `tx`. Le thread s'arrête
    /// quand `tx` ou l'[`Input`] est fermé, ou sur une erreur du terminal.
    pub fn spawn<M, S, F>(source: S, tx: Sender<M>, map: F) -> Self
    where
        M: Send + 'static,
        S: EventSource,
        F: Fn(Event) -> Option<M> + Send + 'static,
    {
        let (ctl, rx) = mpsc::channel();
        let handle = thread::spawn(move || read_loop(source, &tx, &map, &rx));
        Self { ctl, handle }
    }

    /// Le thread clavier sur le vrai terminal.
    pub fn spawn_crossterm<M, F>(tx: Sender<M>, map: F) -> Self
    where
        M: Send + 'static,
        F: Fn(Event) -> Option<M> + Send + 'static,
    {
        Self::spawn(CrosstermEvents, tx, map)
    }

    /// Met le thread en pause et attend sa confirmation : au retour, plus aucune lecture du
    /// terminal jusqu'à [`Self::resume`].
    ///
    /// # Errors
    /// Pas de confirmation dans le délai, ou thread arrêté.
    pub fn pause(&self, timeout: Duration) -> Result<(), TerminalError> {
        let (ack_tx, ack_rx) = mpsc::channel();
        self.ctl
            .send(Ctl::Pause(ack_tx))
            .map_err(|_| TerminalError::InputGone)?;
        ack_rx.recv_timeout(timeout).map_err(|e| match e {
            RecvTimeoutError::Timeout => TerminalError::PauseTimeout,
            RecvTimeoutError::Disconnected => TerminalError::InputGone,
        })
    }

    /// Relance la lecture.
    ///
    /// # Errors
    /// Thread arrêté.
    pub fn resume(&self) -> Result<(), TerminalError> {
        self.ctl
            .send(Ctl::Resume)
            .map_err(|_| TerminalError::InputGone)
    }

    /// Le thread tourne encore.
    #[must_use]
    pub fn is_alive(&self) -> bool {
        !self.handle.is_finished()
    }
}

fn read_loop<M, S: EventSource>(
    mut source: S,
    tx: &Sender<M>,
    map: &impl Fn(Event) -> Option<M>,
    ctl: &Receiver<Ctl>,
) {
    let mut paused = false;
    loop {
        if paused {
            match ctl.recv() {
                Ok(Ctl::Resume) => paused = false,
                Ok(Ctl::Pause(ack)) => {
                    let _ = ack.send(());
                }
                Err(_) => return,
            }
            continue;
        }
        match ctl.try_recv() {
            Ok(Ctl::Pause(ack)) => {
                // Hors de `poll` et de `read` : plus aucune lecture jusqu'à la reprise.
                paused = true;
                let _ = ack.send(());
                continue;
            }
            Ok(Ctl::Resume) | Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => return,
        }
        match source.poll(POLL_INTERVAL) {
            Ok(true) => match source.read() {
                Ok(ev) => {
                    if let Some(m) = map(ev)
                        && tx.send(m).is_err()
                    {
                        return;
                    }
                }
                Err(_) => return,
            },
            Ok(false) => {}
            Err(_) => return,
        }
    }
}

/// Commande lancée au premier plan à la place de la TUI (`shellOpts` de `view/exec.go`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChildCommand {
    /// Programme (cherché dans le `PATH`).
    pub program: String,
    /// Arguments, passés tels quels.
    pub args: Vec<String>,
    /// Variables ajoutées à l'environnement hérité (`cmd.Env`, `KUBE_EDITOR` de l'edit).
    pub env: Vec<(String, String)>,
    /// Efface l'écran avant (`shellOpts.clear`, `clearScreen`).
    pub clear: bool,
    /// Préfixe du flash d'erreur quand l'enfant échoue (`Edit command failed`) ; `None` : un
    /// code de sortie non nul ne s'affiche pas.
    pub failure: Option<String>,
}

impl ChildCommand {
    /// Une commande et ses arguments.
    pub fn new(
        program: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    /// Le flash d'erreur d'un passage de main terminé (`runK` puis `editRes`) : l'enfant
    /// introuvable, ou sorti en erreur (`command failed. Check k9s logs: exit status N`). Un
    /// enfant tué par un signal ne compte pas comme une erreur (`!ex.Exited()`).
    #[must_use]
    pub fn failure_message(&self, res: &Result<HandoverReport, TerminalError>) -> Option<String> {
        let err = match res {
            Ok(r) => {
                let code = r.status.code()?;
                if code == 0 {
                    return None;
                }
                format!("command failed. Check k9s logs: exit status {code}")
            }
            Err(e) => e.to_string(),
        };
        Some(match &self.failure {
            Some(p) => format!("{p}: {err}"),
            None if res.is_err() => err,
            None => return None,
        })
    }
}

/// Fin d'un passage de main.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandoverReport {
    /// Code de sortie de l'enfant.
    pub status: ExitStatus,
    /// Un SIGINT (Ctrl-C) est arrivé pendant l'enfant ; l'application l'a ignoré.
    pub sigint: bool,
}

/// Résultat de [`hand_over`].
#[derive(Debug)]
pub struct Handover<M> {
    /// L'enfant a tourné, ou pourquoi non.
    pub result: Result<HandoverReport, TerminalError>,
    /// Messages non clavier trouvés dans le canal pendant la purge, dans l'ordre : à traiter.
    pub pending: Vec<M>,
}

/// Rend le terminal à `cmd`, attend sa fin, puis reprend le terminal (ADR-015).
///
/// `rx` est le canal de la boucle : les messages qui vérifient `is_input` (touches tapées avant
/// le passage de main) sont jetés, les autres rendus dans [`Handover::pending`]. Le thread de
/// lecture repart dans tous les cas, sinon l'application est sourde.
pub fn hand_over<M>(
    terminal: &mut DefaultTerminal,
    input: &Input,
    rx: &Receiver<M>,
    is_input: impl Fn(&M) -> bool,
    cmd: &ChildCommand,
) -> Handover<M> {
    // 1. Plus personne ne lit le clavier, confirmé.
    if let Err(e) = input.pause(PAUSE_TIMEOUT) {
        let _ = input.resume();
        return Handover {
            result: Err(e),
            pending: Vec::new(),
        };
    }
    // 2. Les touches déjà lues appartiennent à l'application, pas à l'enfant : jetées.
    let pending = rx.try_iter().filter(|m| !is_input(m)).collect();

    let result = run_child(terminal, cmd);
    let resumed = input.resume();
    Handover {
        result: result.and_then(|r| resumed.map(|()| r)),
        pending,
    }
}

/// Terminal en mode normal, enfant au premier plan, puis terminal repris quoi qu'il arrive.
fn run_child(
    terminal: &mut DefaultTerminal,
    cmd: &ChildCommand,
) -> Result<HandoverReport, TerminalError> {
    // 3. Mode normal : sortie de l'écran alternatif, mode brut coupé, curseur visible.
    let restored = ratatui::try_restore().map_err(TerminalError::Terminal);

    let child = restored.and_then(|()| {
        // 4. Ctrl-C envoie SIGINT à tout le groupe de premier plan : un handler (et non
        //    SIG_IGN, hérité par l'enfant) garde l'application en vie.
        let got_sigint = Arc::new(AtomicBool::new(false));
        let sig = signal_hook::flag::register(signal_hook::consts::SIGINT, got_sigint.clone())
            .map_err(TerminalError::Signal)?;
        if cmd.clear {
            // `clearScreen` : `\033[H\033[2J`.
            let _ = crossterm::execute!(
                io::stdout(),
                crossterm::cursor::MoveTo(0, 0),
                Clear(ClearType::All)
            );
        }
        let status = Command::new(&cmd.program)
            .args(&cmd.args)
            .envs(cmd.env.iter().map(|(k, v)| (k, v)))
            .status();
        signal_hook::low_level::unregister(sig);
        let status = status.map_err(|source| TerminalError::Spawn {
            program: cmd.program.clone(),
            source,
        })?;
        Ok(HandoverReport {
            status,
            sigint: got_sigint.load(Ordering::Relaxed),
        })
    });

    // 5. Reprise : mode brut, écran alternatif effacé, nouveau `Terminal` (tampons vides, donc
    //    le prochain `draw` redessine tout).
    let resumed = resume_terminal().map(|t| *terminal = t);
    let report = child?;
    resumed.map_err(TerminalError::Terminal)?;
    Ok(report)
}

/// Ce que fait `ratatui::init`, sans réinstaller le hook de panique à chaque passage de main.
fn resume_terminal() -> io::Result<Terminal<CrosstermBackend<Stdout>>> {
    crossterm::terminal::enable_raw_mode()?;
    let mut out = io::stdout();
    crossterm::execute!(out, EnterAlternateScreen, Clear(ClearType::All))?;
    Terminal::new(CrosstermBackend::new(out))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use crossterm::event::{KeyCode, KeyEvent};

    use super::*;

    /// Source factice : rend les événements d'une file partagée, compte les lectures.
    #[derive(Clone)]
    struct Fake {
        queue: Arc<Mutex<VecDeque<Event>>>,
        reads: Arc<Mutex<usize>>,
    }

    impl EventSource for Fake {
        fn poll(&mut self, timeout: Duration) -> io::Result<bool> {
            if self.queue.lock().unwrap().is_empty() {
                thread::sleep(timeout.min(Duration::from_millis(5)));
                return Ok(false);
            }
            Ok(true)
        }
        fn read(&mut self) -> io::Result<Event> {
            *self.reads.lock().unwrap() += 1;
            self.queue
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| io::Error::other("vide"))
        }
    }

    fn key(c: char) -> Event {
        Event::Key(KeyEvent::from(KeyCode::Char(c)))
    }

    #[test]
    fn pause_avec_accuse_puis_reprise() {
        let fake = Fake {
            queue: Arc::default(),
            reads: Arc::default(),
        };
        let (tx, rx) = mpsc::channel();
        let input = Input::spawn(fake.clone(), tx, Some);

        fake.queue.lock().unwrap().push_back(key('a'));
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), key('a'));

        input.pause(PAUSE_TIMEOUT).unwrap();
        let reads = *fake.reads.lock().unwrap();
        fake.queue.lock().unwrap().push_back(key('b'));
        // En pause : la touche reste pour l'enfant, aucune lecture.
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        assert_eq!(*fake.reads.lock().unwrap(), reads);
        assert_eq!(fake.queue.lock().unwrap().len(), 1);

        // Une seconde pause est confirmée aussi.
        input.pause(PAUSE_TIMEOUT).unwrap();
        input.resume().unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), key('b'));
        assert!(input.is_alive());
    }

    #[test]
    fn message_d_echec_de_l_enfant() {
        use std::os::unix::process::ExitStatusExt;

        let report = |raw| {
            Ok(HandoverReport {
                status: ExitStatus::from_raw(raw),
                sigint: false,
            })
        };
        let mut c = ChildCommand::new("kubectl", ["edit"]);
        assert_eq!(c.failure_message(&report(256)), None, "sans préfixe : muet");
        c.failure = Some("Edit command failed".to_owned());
        assert_eq!(c.failure_message(&report(0)), None);
        assert_eq!(
            c.failure_message(&report(256)).as_deref(),
            Some("Edit command failed: command failed. Check k9s logs: exit status 1")
        );
        assert_eq!(c.failure_message(&report(9)), None, "tué par un signal");
        let e = Err(TerminalError::Spawn {
            program: "kubectl".to_owned(),
            source: io::Error::from(io::ErrorKind::NotFound),
        });
        assert!(
            c.failure_message(&e)
                .is_some_and(|m| m.starts_with("Edit command failed: lancement de kubectl"))
        );
    }

    #[test]
    fn arret_quand_le_canal_ferme() {
        let fake = Fake {
            queue: Arc::default(),
            reads: Arc::default(),
        };
        let (tx, rx) = mpsc::channel::<Event>();
        let input = Input::spawn(fake.clone(), tx, Some);
        drop(rx);
        fake.queue.lock().unwrap().push_back(key('x'));
        for _ in 0..100 {
            if !input.is_alive() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!input.is_alive());
        assert!(matches!(
            input.pause(Duration::from_millis(50)),
            Err(TerminalError::InputGone)
        ));
    }
}
