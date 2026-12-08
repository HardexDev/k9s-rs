//! La boucle : terminal, thread clavier, canal des messages, `update` puis `view`.
//!
//! Les [`Cmd`] de terminal (quitter, rendre la main) sont traités ici ; les autres (commande
//! `:` à interpréter, sauvegarde) sont confiés à l'appelant, sur le même thread.

use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use crate::app::{AppState, Cmd, Msg, update};
use crate::flash::FlashLevel;
use crate::frame;
use crate::terminal::{Input, hand_over};

/// Période des `Msg::Tick`.
pub const TICK: Duration = Duration::from_millis(250);

/// Le canal des messages de l'application.
#[derive(Debug)]
pub struct Runtime {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

impl Runtime {
    /// Nouveau canal.
    #[must_use]
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { tx, rx }
    }

    /// Un émetteur, pour les tâches (infos cluster, watchers…).
    #[must_use]
    pub fn sender(&self) -> Sender<Msg> {
        self.tx.clone()
    }

    /// Prend le terminal et tourne jusqu'à `Cmd::Quit` ; le terminal est rendu dans tous les
    /// cas. `on_cmd` reçoit `Cmd::Command` et `Cmd::Persist`.
    ///
    /// # Errors
    /// Erreur d'écriture sur le terminal.
    pub fn run(
        self,
        state: &mut AppState,
        mut on_cmd: impl FnMut(&mut AppState, Cmd),
    ) -> io::Result<()> {
        let mut terminal = ratatui::init();
        let input = Input::spawn_crossterm(self.tx.clone(), Msg::from_event);
        let res = (|| {
            let mut queue = VecDeque::new();
            let mut last_tick = Instant::now();
            loop {
                terminal.draw(|f| frame::view(state, f))?;
                match self.rx.recv_timeout(TICK) {
                    Ok(m) => queue.push_back(m),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return Ok(()),
                }
                if last_tick.elapsed() >= TICK {
                    last_tick = Instant::now();
                    queue.push_back(Msg::Tick(last_tick));
                }
                while let Some(m) = queue.pop_front() {
                    let mut cmds: VecDeque<Cmd> = update(state, m).into();
                    while let Some(c) = cmds.pop_front() {
                        match c {
                            Cmd::Quit => return Ok(()),
                            Cmd::Handover(child) => {
                                let h = hand_over(
                                    &mut terminal,
                                    &input,
                                    &self.rx,
                                    Msg::is_input,
                                    &child,
                                );
                                queue.extend(h.pending);
                                if let Some(e) = child.failure_message(&h.result) {
                                    queue.push_back(Msg::Flash(FlashLevel::Err, e));
                                }
                            }
                            other => {
                                on_cmd(state, other);
                                // Ce que l'appelant renvoie à la boucle (`AppState::post`).
                                cmds.extend(state.take_posted());
                            }
                        }
                    }
                }
            }
        })();
        ratatui::restore();
        res
    }
}
