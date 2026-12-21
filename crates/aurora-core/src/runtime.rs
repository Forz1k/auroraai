use super::{Assistant, Source};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use tokio::sync::mpsc::{self, Receiver, Sender};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    MaximumQuality,
    Balanced,
    LowResource,
    Gaming,
    Offline,
    Custom,
}
pub const PROFILES: [Profile; 6] = [
    Profile::MaximumQuality,
    Profile::Balanced,
    Profile::LowResource,
    Profile::Gaming,
    Profile::Offline,
    Profile::Custom,
];
pub struct Limits {
    pub threads: usize,
    pub ctx: usize,
    pub tokens: usize,
    pub keep: i32,
    pub llm: bool,
}
impl Profile {
    pub fn configured() -> Self {
        let env = std::env::var("AURORA_MODE").unwrap_or_default();
        PROFILES
            .into_iter()
            .find(|p| env.eq_ignore_ascii_case(&format!("{p:?}")))
            .unwrap_or(Self::Balanced)
    }
    pub fn limits(self) -> Limits {
        fn custom(k: &str, d: usize, max: usize) -> usize {
            std::env::var(k)
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(d)
                .clamp(1, max)
        }
        let (threads, ctx, tokens, keep, llm) = match self {
            Self::MaximumQuality => (10, 8192, 1024, 300, true),
            Self::Balanced => (6, 4096, 512, 90, true),
            Self::LowResource => (3, 2048, 192, 0, true),
            Self::Gaming | Self::Offline => (1, 1024, 96, 0, false),
            Self::Custom => (
                custom("AURORA_THREADS", 4, 16),
                custom("AURORA_CTX", 4096, 8192).max(512),
                custom("AURORA_TOKENS", 512, 2048),
                30,
                true,
            ),
        };
        Limits {
            threads,
            ctx,
            tokens,
            keep,
            llm,
        }
    }
}
#[derive(Debug)]
pub enum Event {
    Part(String),
    Done(Result<(), String>),
}
pub struct Task {
    pub id: u64,
    pub events: Receiver<Event>,
    token: CancellationToken,
}
impl Task {
    pub fn cancel(&self) {
        self.token.cancel()
    }
}
impl Drop for Task {
    fn drop(&mut self) {
        self.cancel()
    }
}
struct Job {
    q: String,
    source: Source,
    profile: Profile,
    token: CancellationToken,
    out: Sender<Event>,
}
type Wake = Arc<dyn Fn() + Send + Sync>;
pub struct Runtime {
    high: Sender<Job>,
    low: Sender<Job>,
    shutdown: CancellationToken,
    pub alarms: Receiver<String>,
}
impl Drop for Runtime {
    fn drop(&mut self) {
        self.shutdown.cancel()
    }
}
impl Runtime {
    pub fn start(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self::with(Assistant::open().map_err(|e| e.to_string()), Arc::new(wake))
    }
    fn with(mut assistant: Result<Assistant, String>, wake: Wake) -> Self {
        let (high, mut h) = mpsc::channel::<Job>(4);
        let (low, mut l) = mpsc::channel::<Job>(2);
        let (tx, alarms) = mpsc::channel(32);
        let shutdown = CancellationToken::new();
        let stop = shutdown.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            rt.block_on(async move{
 let mut interval=tokio::time::interval(std::time::Duration::from_secs(1));
 interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
 loop{
 let job=tokio::select!{biased;
 _=stop.cancelled()=>break,
 Some(job)=h.recv()=>job,
 _=interval.tick()=>{
 if let Ok(ref a)=assistant{
 if let Ok(due)=super::local::due(&a.db){
 for text in due{tokio::select!{_=stop.cancelled()=>return,_=tx.send(text)=>wake()}}
 }}
 continue},
 Some(job)=l.recv()=>job,
 };
 let Job{source,q,profile,token,out}=job;
 let result=tokio::select!{biased;
 _=stop.cancelled()=>break,
 _=token.cancelled()=>continue,
 result=async{
 let a=assistant.as_mut().map_err(|e|e.clone())?;
 a.request(source,&q,profile,|part|async{
 let ok=out.send(Event::Part(part)).await.is_ok();
 wake();ok
 }).await.map_err(|e|e.to_string())
 }=>result};
 tokio::select!{biased;_=stop.cancelled()=>break,_=token.cancelled()=>{},_=out.send(Event::Done(result))=>wake()}
 }
 });
        });
        Self {
            high,
            low,
            shutdown,
            alarms,
        }
    }
    pub fn submit(
        &self,
        source: Source,
        q: String,
        profile: Profile,
        background: bool,
    ) -> Result<Task, &'static str> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if q.len() > 8192 {
            return Err("Слишком длинный запрос");
        }
        let (out, events) = mpsc::channel(32);
        let token = self.shutdown.child_token();
        let job = Job {
            q,
            source,
            profile,
            out,
            token: token.clone(),
        };
        (if background { &self.low } else { &self.high })
            .try_send(job)
            .map_err(|_| "Очередь заполнена или ядро остановлено")?;
        Ok(Task {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            events,
            token,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };
    #[test]
    fn cancel_stalled_http_and_skip_pending_writes() {
        for phase in 0..3 {
            let socket = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut app = Assistant::new(
                rusqlite::Connection::open_in_memory().unwrap(),
                "test".into(),
            )
            .unwrap();
            app.endpoint = format!("http://{}/", socket.local_addr().unwrap());
            let (sent, ready) = std::sync::mpsc::channel();
            let server = std::thread::spawn(move || {
                let (mut s, _) = socket.accept().unwrap();
                s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut buf = [0; 4096];
                let _ = s.read(&mut buf).unwrap();
                if phase > 0 {
                    s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10000\r\n\r\n")
                        .unwrap()
                }
                if phase == 2 {
                    s.write_all(b"{\"message\":{\"content\":\"123\"}}\n")
                        .unwrap()
                }
                sent.send(()).unwrap();
                loop {
                    match s.read(&mut buf) {
                        Ok(0) => break,
                        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
                        Err(e) => panic!("{e}"),
                        _ => (),
                    }
                }
            });
            let r = Runtime::with(Ok(app), Arc::new(|| {}));
            let submit = |s: &str, b| r.submit(Source::Keyboard, s.into(), Profile::Balanced, b);
            let mut active = submit("hello", false).unwrap();
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            if phase == 2 {
                assert!(matches!(
                    active.events.blocking_recv(),
                    Some(Event::Part(_))
                ))
            }
            let a = submit("запомни missed", true).unwrap();
            let b = submit("запомни missed", true).unwrap();
            assert!(submit("x", true).is_err());
            a.cancel();
            b.cancel();
            let mut next = submit("память", false).unwrap();
            assert_ne!(active.id, next.id);
            let start = Instant::now();
            active.cancel();
            let ui = start.elapsed();
            assert!(
                matches!(next.events.blocking_recv(),Some(Event::Part(s)) if !s.contains("missed"))
            );
            let next_time = start.elapsed();
            server.join().unwrap();
            println!(
                "phase={phase} signal={ui:?} next={next_time:?} peer_closed={:?}",
                start.elapsed()
            );
            assert!(next_time < Duration::from_secs(2));
            drop(r);
        }
    }
    #[test]
    fn connection_failure_does_not_block_local_tools() {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut a = Assistant::new(
            rusqlite::Connection::open_in_memory().unwrap(),
            "test".into(),
        )
        .unwrap();
        a.endpoint = format!("http://{}/", socket.local_addr().unwrap());
        drop(socket);
        let rt = Runtime::with(Ok(a), Arc::new(|| {}));
        let mut t = rt
            .submit(Source::Keyboard, "привет".into(), Profile::Balanced, false)
            .unwrap();
        assert!(matches!(
            t.events.blocking_recv(),
            Some(Event::Done(Err(_)))
        ));
        let mut next = rt
            .submit(Source::Keyboard, "5 + 6".into(), Profile::Balanced, false)
            .unwrap();
        assert!(matches!(next.events.blocking_recv(),Some(Event::Part(s)) if s=="11"));
    }
}
