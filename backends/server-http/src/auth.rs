//! The access token: compared in constant time, and wrong ones slow their sender down.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

/// Wrong tokens that cost nothing: a typo, a stale bookmark.
const FREE_TRIES: u32 = 3;
const FIRST_WAIT: Duration = Duration::from_millis(500);
const LONGEST_WAIT: Duration = Duration::from_secs(5);
/// An address that has been quiet this long is forgotten.
const FORGET_AFTER: Duration = Duration::from_secs(600);
const MOST_REMEMBERED: usize = 10_000;

/// Equal without stopping at the first difference, whatever the lengths.
fn same_token(given: &str, expected: &str) -> bool {
    let (given, expected) = (Sha256::digest(given), Sha256::digest(expected));
    given
        .iter()
        .zip(expected.iter())
        .fold(0u8, |diff, (a, b)| diff | (a ^ b))
        == 0
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Right,
    Wrong,
    /// The address has too many attempts waiting; this one was not looked at.
    TooMany,
}

struct Offender {
    failures: u32,
    /// No token from this address is looked at before this.
    next: Instant,
}

fn wait_after(failures: u32) -> Duration {
    if failures < FREE_TRIES {
        return Duration::ZERO;
    }
    FIRST_WAIT
        .saturating_mul(1 << (failures - FREE_TRIES).min(16))
        .min(LONGEST_WAIT)
}

/// Looks at the tokens of one address one after another, ever further apart while they are
/// wrong. Other addresses are not held up. Behind a reverse proxy every front end has the same
/// address.
#[derive(Default)]
pub(crate) struct Gatekeeper(Mutex<HashMap<IpAddr, Offender>>);

impl Gatekeeper {
    fn lock(&self) -> MutexGuard<'_, HashMap<IpAddr, Offender>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) async fn check(
        &self,
        from: IpAddr,
        given: &SecretString,
        expected: &SecretString,
        patience: Duration,
    ) -> Verdict {
        let give_up = Instant::now() + patience;
        loop {
            let until = {
                let mut offenders = self.lock();
                let now = Instant::now();
                match offenders.get(&from) {
                    Some(o) if o.next > now => o.next,
                    _ => {
                        // Looked at and noted in one step, so attempts that arrive together
                        // are counted one by one.
                        if same_token(given.expose_secret(), expected.expose_secret()) {
                            offenders.remove(&from);
                            return Verdict::Right;
                        }
                        if offenders.len() >= MOST_REMEMBERED {
                            offenders.retain(|_, o| now < o.next + FORGET_AFTER);
                        }
                        let offender = offenders.entry(from).or_insert(Offender {
                            failures: 0,
                            next: now,
                        });
                        if now > offender.next + FORGET_AFTER {
                            offender.failures = 0;
                        }
                        offender.failures = offender.failures.saturating_add(1);
                        offender.next = now + wait_after(offender.failures);
                        return Verdict::Wrong;
                    }
                }
            };
            if until > give_up {
                return Verdict::TooMany;
            }
            tokio::time::sleep_until(until).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(text: &str) -> SecretString {
        SecretString::from(text)
    }

    #[test]
    fn tokens_must_be_equal_in_full() {
        assert!(same_token("abc", "abc"));
        for wrong in ["", "ab", "abd", "abcd", "ABC"] {
            assert!(!same_token(wrong, "abc"), "{wrong}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn wrong_tokens_wait_longer_and_longer_and_others_are_not_held_up() {
        let gate = Gatekeeper::default();
        let (from, other) = (IpAddr::from([10, 0, 0, 1]), IpAddr::from([10, 0, 0, 2]));
        let right = token("right");
        let patience = Duration::from_secs(10);
        let start = Instant::now();
        for _ in 0..3 {
            let v = gate.check(from, &token("no"), &right, patience).await;
            assert_eq!(v, Verdict::Wrong);
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
        for _ in 0..3 {
            gate.check(from, &token("no"), &right, patience).await;
        }
        // 0.5 s, 1 s and 2 s of waiting.
        assert!(start.elapsed() >= Duration::from_millis(3500));
        let before = Instant::now();
        let v = gate.check(other, &right, &right, patience).await;
        assert_eq!((v, before.elapsed()), (Verdict::Right, Duration::ZERO));
        // The right token from the offending address waits its turn, then clears the record.
        let v = gate.check(from, &right, &right, patience).await;
        assert_eq!(v, Verdict::Right);
        assert!(before.elapsed() >= Duration::from_secs(4));
        let before = Instant::now();
        gate.check(from, &token("no"), &right, patience).await;
        assert_eq!(before.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn attempts_that_arrive_together_are_taken_one_by_one() {
        let gate = std::sync::Arc::new(Gatekeeper::default());
        let from = IpAddr::from([10, 0, 0, 1]);
        let start = Instant::now();
        let mut attempts = tokio::task::JoinSet::new();
        for _ in 0..40 {
            let gate = gate.clone();
            attempts.spawn(async move {
                let patience = Duration::from_secs(10);
                gate.check(from, &token("no"), &token("right"), patience)
                    .await
            });
        }
        let verdicts = attempts.join_all().await;
        let looked_at = verdicts.iter().filter(|v| **v == Verdict::Wrong).count();
        assert!(
            looked_at <= 8,
            "{looked_at} tokens tried in {:?}",
            start.elapsed()
        );
        assert!(verdicts.contains(&Verdict::TooMany));
    }
}
