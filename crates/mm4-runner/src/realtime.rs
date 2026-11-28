//! A wall clock for real runs, whose waits the operator can cut short
//! (press Return in `gj run --real-time`).

use crate::run::Clock;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct RealClock {
    /// A message here ends the wait in progress (older ones are dropped
    /// when a wait starts, so a Return pressed earlier doesn't skip it).
    skips: Option<Receiver<()>>,
    /// Say on stderr when a wait starts and how to skip it.
    pub announce: bool,
}

impl RealClock {
    pub fn new() -> RealClock {
        RealClock {
            skips: None,
            announce: false,
        }
    }

    /// A clock whose waits end early when `skips` gets a message.
    pub fn with_skips(skips: Receiver<()>) -> RealClock {
        RealClock {
            skips: Some(skips),
            announce: true,
        }
    }
}

impl Default for RealClock {
    fn default() -> Self {
        RealClock::new()
    }
}

impl Clock for RealClock {
    fn now(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64())
    }

    fn sleep(&mut self, seconds: f64) {
        if seconds.is_finite() && seconds > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(seconds));
        }
    }

    fn wait(&mut self, seconds: f64) -> f64 {
        if !seconds.is_finite() || seconds <= 0.0 {
            return 0.0;
        }
        let Some(rx) = &self.skips else {
            self.sleep(seconds);
            return seconds;
        };
        while rx.try_recv().is_ok() {}
        if self.announce && seconds >= 1.0 {
            eprintln!("  waiting {seconds:.0} s — press Return to skip");
        }
        let start = Instant::now();
        match rx.recv_timeout(Duration::from_secs_f64(seconds)) {
            Ok(()) => start.elapsed().as_secs_f64().min(seconds),
            Err(RecvTimeoutError::Timeout) => seconds,
            Err(RecvTimeoutError::Disconnected) => {
                let left = seconds - start.elapsed().as_secs_f64();
                self.sleep(left);
                seconds
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skip_ends_the_wait_early() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut clock = RealClock::with_skips(rx);
        clock.announce = false;
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            let _ = tx.send(());
        });
        let waited = clock.wait(30.0);
        let _ = t.join();
        assert!(waited < 5.0, "{waited}");
        assert!(waited >= 0.1, "{waited}");
    }

    #[test]
    fn an_earlier_skip_does_not_count() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut clock = RealClock::with_skips(rx);
        clock.announce = false;
        let _ = tx.send(());
        let waited = clock.wait(0.2);
        assert!((waited - 0.2).abs() < 1e-9);
    }
}
