//! La couture entre la vue des logs et le cluster (`dao.Loggable.TailLogs`, `LogChan`).
//!
//! La vue demande des flux à une [`LogSource`] et lit leurs événements dans une [`Inbox`] à
//! chaque `Msg::Tick`. La source réelle (binaire) ouvre une tâche par conteneur et réveille la
//! boucle quand des lignes arrivent ; les tests branchent une source factice.

use std::any::Any;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use super::item::LogItem;
use super::options::LogRequest;

/// Ce qu'un flux envoie à la vue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogEvent {
    /// Une ligne (ou une erreur du flux à afficher comme ligne, `ToErrLogItem`).
    Line(LogItem),
    /// Les flux n'ont pas pu partir (`LogFailed`) : flash d'erreur et ligne rouge.
    Failed(String),
}

#[derive(Debug, Default)]
struct InboxState {
    events: VecDeque<LogEvent>,
    cap: usize,
    dropped: u64,
}

/// La boîte de réception des flux : bornée, les plus vieilles lignes sortent d'abord (elles
/// sortiraient de toute façon du buffer de la vue). Partagée entre la vue et les tâches.
#[derive(Debug, Clone, Default)]
pub struct Inbox(Arc<Mutex<InboxState>>);

impl Inbox {
    /// Une boîte de `cap` événements au plus.
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Self(Arc::new(Mutex::new(InboxState {
            cap: cap.max(1),
            ..InboxState::default()
        })))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, InboxState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Dépose un événement ; vrai si la boîte était vide (l'appelant réveille la boucle).
    pub fn push(&self, ev: LogEvent) -> bool {
        let mut st = self.lock();
        let was_empty = st.events.is_empty();
        if st.events.len() >= st.cap {
            st.events.pop_front();
            st.dropped += 1;
        }
        st.events.push_back(ev);
        was_empty
    }

    /// Prend tout ce qui est arrivé.
    #[must_use]
    pub fn drain(&self) -> Vec<LogEvent> {
        self.lock().events.drain(..).collect()
    }

    /// Événements jetés faute de place.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.lock().dropped
    }
}

/// Les flux en cours : les lâcher les arrête.
pub type Streams = Box<dyn Any>;

/// D'où viennent les logs. Appelée depuis le thread de l'UI : ne bloque jamais.
pub trait LogSource {
    /// Démarre les flux de `req` (un par conteneur, et par pod d'un sélecteur) ; leurs
    /// événements vont dans `inbox`.
    fn tail(&self, req: &LogRequest, inbox: Inbox) -> Streams;

    /// Ce qui réveille la boucle quand une visionneuse externe écrit (ADR-039) ; `None` : le
    /// panneau terminal suit au rythme des ticks.
    fn waker(&self) -> Option<crate::views::term::Wake> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boite_bornee() {
        let ib = Inbox::new(2);
        assert!(ib.push(LogEvent::Failed("a".into())), "vide : réveil");
        assert!(!ib.push(LogEvent::Failed("b".into())));
        ib.push(LogEvent::Failed("c".into()));
        assert_eq!(ib.dropped(), 1);
        assert_eq!(
            ib.drain(),
            [LogEvent::Failed("b".into()), LogEvent::Failed("c".into())]
        );
        assert!(ib.drain().is_empty());
    }
}
