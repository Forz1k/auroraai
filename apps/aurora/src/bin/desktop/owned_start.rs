//! One owned start attempt, independent result channel per click. A cancelled
//! attempt cannot attach a late result to a newer start; dropping a returned
//! owned Worker stops its job. No background retries.
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
};
pub(super) struct OwnedStart<T> {
    cancelled: Arc<AtomicBool>,
    result: Receiver<T>,
}
impl<T> Drop for OwnedStart<T> {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}
impl<T: Send + 'static> OwnedStart<T> {
    pub(super) fn start(
        work: impl FnOnce(&AtomicBool) -> T + Send + 'static,
        wake: impl FnOnce() + Send + 'static,
    ) -> io::Result<Self> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let token = cancelled.clone();
        let (tx, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("aurora-approved-voice-start".into())
            .spawn(move || {
                if !token.load(Ordering::Acquire) {
                    let value = work(&token);
                    if !token.load(Ordering::Acquire) {
                        let _ = tx.send(value);
                    } // disconnected receiver drops any owned value
                }
                wake();
            })?;
        Ok(Self { cancelled, result })
    }
    pub(super) fn poll(&self) -> Result<T, TryRecvError> {
        self.result.try_recv()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn one_shot_voice_owned_start_drops_late_worker_after_cancel_and_generation_is_separate() {
        struct Probe(mpsc::Sender<()>);
        impl Drop for Probe {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let (started, rs) = mpsc::channel();
        let (release, rr) = mpsc::channel();
        let (dropped, rd) = mpsc::channel();
        let pending = OwnedStart::start(
            move |cancel| {
                started.send(()).unwrap();
                rr.recv_timeout(Duration::from_secs(2)).unwrap();
                assert!(cancel.load(Ordering::Acquire));
                Probe(dropped)
            },
            || {},
        )
        .unwrap();
        rs.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(pending.poll(), Err(TryRecvError::Empty)));
        drop(pending);
        release.send(()).unwrap();
        rd.recv_timeout(Duration::from_secs(2)).unwrap();
        let (wake, done) = mpsc::channel();
        let next = OwnedStart::start(
            |_| 7,
            move || {
                let _ = wake.send(());
            },
        )
        .unwrap();
        done.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(next.poll().unwrap(), 7);
    }
}
