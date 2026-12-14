use futures::future::{select, Either};
use std::future::Future;
use tokio::sync::watch;

pub const CANCELLED: &str = "Подготовка отменена";

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Preparing,
    Cancelled,
    Committed,
}

#[derive(Clone)]
pub struct Preparation(watch::Sender<State>);

impl Preparation {
    pub fn new() -> Self {
        Self(watch::channel(State::Preparing).0)
    }

    pub fn cancellable(&self) -> bool {
        *self.0.borrow() == State::Preparing
    }

    pub fn cancel(&self) -> bool {
        self.transition(State::Cancelled)
    }

    pub fn commit(&self) -> Result<(), String> {
        self.transition(State::Committed)
            .then_some(())
            .ok_or_else(|| CANCELLED.into())
    }

    fn transition(&self, next: State) -> bool {
        self.0.send_if_modified(|state| {
            if *state != State::Preparing {
                return false;
            }
            *state = next;
            true
        })
    }

    pub async fn wait<T>(
        &self,
        work: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let mut state = self.0.subscribe();
        let cancelled = async move {
            let _ = state.wait_for(|state| *state == State::Cancelled).await;
        };
        match select(Box::pin(cancelled), Box::pin(work)).await {
            Either::Left(_) => Err(CANCELLED.into()),
            Either::Right((result, _)) => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_and_spawn_commit_are_mutually_exclusive() {
        let preparation = Preparation::new();
        assert!(preparation.cancel());
        assert!(preparation.commit().is_err());
        assert_eq!(
            futures::executor::block_on(
                preparation.wait(std::future::pending::<Result<(), String>>())
            ),
            Err(CANCELLED.into())
        );
        let preparation = Preparation::new();
        preparation.commit().unwrap();
        assert!(!preparation.cancel());
    }
}
