//! A short, bounded wait between tries of a read that a remote may refuse for a moment (GitHub, a
//! git host): a blip must not cost a finished run its verdict.

use std::fmt::Display;
use std::time::Duration;

/// The waits between the tries of a read: one try more than there are waits.
#[derive(Debug, Clone)]
pub struct Backoff(Vec<Duration>);

impl Default for Backoff {
    /// Four tries within a quarter of a minute.
    fn default() -> Self {
        Self::new([1, 3, 9].map(Duration::from_secs))
    }
}

impl Backoff {
    /// A backoff with these waits.
    #[must_use]
    pub fn new(waits: impl Into<Vec<Duration>>) -> Self {
        Self(waits.into())
    }

    /// Runs `read` until it succeeds or the tries are used up. `what` names it in the log.
    ///
    /// # Errors
    /// The last try's error.
    pub async fn read<T, E, Fut>(&self, what: &str, mut read: impl FnMut() -> Fut) -> Result<T, E>
    where
        E: Display,
        Fut: Future<Output = Result<T, E>>,
    {
        for wait in &self.0 {
            match read().await {
                Ok(value) => return Ok(value),
                Err(error) => {
                    tracing::warn!(%error, what, ?wait, "a remote read failed; trying again");
                }
            }
            tokio::time::sleep(*wait).await;
        }
        read().await
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[tokio::test]
    async fn a_read_is_tried_once_more_than_there_are_waits() {
        let tries = Cell::new(0);
        let backoff = Backoff::new([Duration::ZERO; 2]);
        let failing = backoff
            .read("t", || {
                tries.set(tries.get() + 1);
                async { Err::<(), _>("no") }
            })
            .await;
        assert_eq!((failing, tries.get()), (Err("no"), 3));

        tries.set(0);
        let second = backoff
            .read("t", || {
                tries.set(tries.get() + 1);
                let n = tries.get();
                async move { if n < 2 { Err("no") } else { Ok(n) } }
            })
            .await;
        assert_eq!(second, Ok(2));
    }
}
