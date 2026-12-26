//! UI-neutral, owner-controlled lifetime around the one-shot proposal host.
//! No application state, credential, model or voice access.
use super::*;
use std::sync::mpsc::{self, Receiver};

pub struct PrivateDisplay(Zeroizing<String>);
impl PrivateDisplay {
    pub fn text(&self) -> &str {
        &self.0
    }
}
pub enum Event {
    Ready(u16, PrivateDisplay),
    Pending(Ticket),
    Received(Received),
    Closed,
}
pub struct Session {
    cancel: CancellationToken,
    allow: Option<oneshot::Sender<Ticket>>,
    events: Receiver<Event>,
    deadline: std::time::Instant,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
impl Session {
    pub fn start(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (tx, events) = mpsc::channel();
        let (allow, rx) = oneshot::channel();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        // At most Ready, Pending and terminal. No permanent listener or auto-restart.
        std::thread::Builder::new().name("aurora-proposal-v2".into()).spawn(move||{
            let post=|e|{let _=tx.send(e);wake();};
            let result=(||->io::Result<()>{
                let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build()?;
                runtime.block_on(async {
                    let host=tokio::select!{biased;_=token.cancelled()=>return Err(io::ErrorKind::Interrupted.into()),host=Host::bind()=>host?};
                    post(Event::Ready(host.port()?,PrivateDisplay(host.private_display())));
                    let received=host.receive(rx,token.clone(),|ticket|post(Event::Pending(ticket))).await?;
                    if !token.is_cancelled(){post(Event::Received(received));}
                    Ok(())
                })
            })();
            if result.is_err(){post(Event::Closed)}
        })?;
        Ok(Self {
            cancel,
            allow: Some(allow),
            events,
            deadline: std::time::Instant::now() + PAIR_TTL,
        })
    }
    pub fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
    pub fn allow(&mut self, ticket: Ticket) -> bool {
        self.allow.take().is_some_and(|tx| tx.send(ticket).is_ok())
    }
    pub fn valid_for(&self) -> Duration {
        self.deadline
            .saturating_duration_since(std::time::Instant::now())
    }
}
