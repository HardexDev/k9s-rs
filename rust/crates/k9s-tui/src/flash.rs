//! Messages flash (`internal/model/flash.go`) : un message par niveau, effacé après un délai.
//!
//! En Go, une goroutine par message attend le délai puis efface. Ici l'échéance est posée au
//! premier `tick` qui suit le message, et vérifiée aux suivants : l'état reste une valeur, sans
//! horloge lue en interne, donc testable avec des `Instant` choisis.

use std::time::{Duration, Instant};

/// Délai d'effacement d'un flash (`DefaultFlashDelay`).
pub const DEFAULT_FLASH_DELAY: Duration = Duration::from_secs(6);

/// Gravité d'un message (`model.FlashLevel`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlashLevel {
    /// Information.
    Info,
    /// Avertissement.
    Warn,
    /// Erreur.
    Err,
}

/// Un message temporaire et son échéance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timed {
    msg: Option<(FlashLevel, String)>,
    deadline: Option<Instant>,
    delay: Duration,
}

impl Timed {
    /// Aucun message ; `delay` avant effacement.
    #[must_use]
    pub const fn new(delay: Duration) -> Self {
        Self {
            msg: None,
            deadline: None,
            delay,
        }
    }

    /// `SetMessage` : remplace le message en cours. Un texte vide efface.
    pub fn set(&mut self, level: FlashLevel, text: impl Into<String>) {
        let text = text.into();
        self.deadline = None;
        self.msg = (!text.is_empty()).then_some((level, text));
    }

    /// `Clear`.
    pub fn clear(&mut self) {
        self.msg = None;
        self.deadline = None;
    }

    /// Le message affiché.
    #[must_use]
    pub fn message(&self) -> Option<(FlashLevel, &str)> {
        self.msg.as_ref().map(|(l, t)| (*l, t.as_str()))
    }

    /// Fait avancer le temps. Renvoie `true` si le message vient d'être effacé.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.msg.is_none() {
            return false;
        }
        match self.deadline {
            None => {
                self.deadline = Some(now + self.delay);
                false
            }
            Some(d) if now >= d => {
                self.clear();
                true
            }
            Some(_) => false,
        }
    }
}

/// Le flash de l'application (`model.Flash`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlashState(Timed);

impl Default for FlashState {
    fn default() -> Self {
        Self::new(DEFAULT_FLASH_DELAY)
    }
}

impl FlashState {
    /// `NewFlash`.
    #[must_use]
    pub const fn new(delay: Duration) -> Self {
        Self(Timed::new(delay))
    }

    /// `Info`.
    pub fn info(&mut self, msg: impl Into<String>) {
        self.0.set(FlashLevel::Info, msg);
    }

    /// `Warn`.
    pub fn warn(&mut self, msg: impl Into<String>) {
        self.0.set(FlashLevel::Warn, msg);
    }

    /// `Err`.
    pub fn err(&mut self, msg: impl Into<String>) {
        self.0.set(FlashLevel::Err, msg);
    }

    /// `SetMessage`.
    pub fn set(&mut self, level: FlashLevel, msg: impl Into<String>) {
        self.0.set(level, msg);
    }

    /// `Clear`.
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Le message affiché.
    #[must_use]
    pub fn message(&self) -> Option<(FlashLevel, &str)> {
        self.0.message()
    }

    /// Voir [`Timed::tick`].
    pub fn tick(&mut self, now: Instant) -> bool {
        self.0.tick(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn efface_apres_le_delai() {
        let t0 = Instant::now();
        let mut f = FlashState::default();
        assert!(!f.tick(t0));
        f.warn("attention");
        assert_eq!(f.message(), Some((FlashLevel::Warn, "attention")));
        assert!(!f.tick(t0));
        assert!(!f.tick(t0 + Duration::from_secs(5)));
        assert!(f.tick(t0 + DEFAULT_FLASH_DELAY));
        assert_eq!(f.message(), None);
    }

    #[test]
    fn nouveau_message_relance_le_delai() {
        let t0 = Instant::now();
        let mut f = FlashState::default();
        f.info("un");
        f.tick(t0);
        f.err("deux");
        assert!(!f.tick(t0 + Duration::from_secs(5)));
        assert!(!f.tick(t0 + Duration::from_secs(10)));
        assert_eq!(f.message(), Some((FlashLevel::Err, "deux")));
        assert!(f.tick(t0 + Duration::from_secs(11)));
    }

    #[test]
    fn texte_vide_efface() {
        let mut f = FlashState::default();
        f.info("x");
        f.info("");
        assert_eq!(f.message(), None);
    }
}
