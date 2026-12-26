use super::{conversation_v2, Assistant, Mode, Source};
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
    GameState(bool),
    Actions(Option<super::local::actions::Preview>),
    Part(String),
    Done(Result<(), String>),
    PlanInfo(super::intelligence::Info),
    LocalModels(String, Vec<String>),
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
enum JobKind {
    Normal {
        q: String,
        mode: Mode,
        source: Source,
    },
    Conversation(conversation_v2::Approved),
}
struct Job {
    kind: JobKind,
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
 let Job{kind,profile,token,out}=job;
 let result=tokio::select!{biased;
 _=stop.cancelled()=>break,
 _=token.cancelled()=>continue,
 result=async{
 let a=assistant.as_mut().map_err(|e|e.clone())?;
 let (source,q,mode)=match kind{
 JobKind::Normal{source,q,mode}=>(source,q,mode),
 JobKind::Conversation(approved)=>{
  // Dedicated provider route: no local command dispatch, history/memory lookup,
  // PlanInfo/account update event, background job, or voice/microphone action.
  let Some(store)=a.plan.as_mut() else {return Err(conversation_v2::Failure::Unavailable.label().to_string())};
  return conversation_v2::execute(approved,profile.limits().llm,token.clone(),|part|{
    let out=out.clone();let wake=wake.clone();async move {let ok=out.send(Event::Part(part)).await.is_ok();wake();ok}
  },|request,output|async move{
    let choice=super::Choice{registration:request.registration,model:request.model,continue_cloud:false};
    store.send_conversation_once(&choice,&request.text,move|part|{let sink=output.clone();async move{sink.part(part).await}}).await
  }).await.map_err(|e|e.label().to_string());
 }
 };
 let result=a.request_with_cancel(source,&q,profile,&mode,Some(&token),|part|async{
 let ok=out.send(Event::Part(part)).await.is_ok();
 wake();ok
 }).await.map_err(|e|e.to_string());
 if source==Source::Keyboard && super::local::game::is_command(&q){let _=out.send(Event::GameState(a.game.active())).await;wake();}
 if source==Source::Keyboard && super::local::actions::is_command(&q){
 let _=out.send(Event::Actions(a.actions.preview())).await;wake();
 }
 if source==Source::Keyboard && q.split_whitespace().next().is_some_and(|x|x.eq_ignore_ascii_case("/ollama")){
 let _=out.send(Event::LocalModels(a.model.clone(),a.local_catalog.clone())).await;wake();
 }
 if source==Source::Keyboard && !super::local::game::is_command(&q) && !super::local::actions::is_command(&q) && !q.split_whitespace().next().is_some_and(|x|x.eq_ignore_ascii_case("/personality")) && (!matches!(mode,Mode::Local)||q.split_whitespace().next().is_some_and(|x|x.eq_ignore_ascii_case("/chatgpt"))){
 if let Some(info)=a.plan.as_ref().and_then(|p|p.info().ok()){let _=out.send(Event::PlanInfo(info)).await;wake();}
 }
 result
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
        self.submit_routed(source, q, profile, Mode::Local, background)
    }
    pub fn submit_routed(
        &self,
        source: Source,
        q: String,
        profile: Profile,
        mode: Mode,
        background: bool,
    ) -> Result<Task, &'static str> {
        if background && super::local::game::is_command(&q) {
            return Err("Игровые измерения требуют ручной команды");
        }
        if background && super::local::actions::is_command(&q) {
            return Err("План требует явного действия пользователя");
        }
        if background && !matches!(mode, Mode::Local) {
            return Err("Фоновые запросы в облако запрещены");
        }
        if q.len() > 8192 {
            return Err("Слишком длинный запрос");
        }
        self.enqueue(JobKind::Normal { q, mode, source }, profile, background)
    }
    /// A one-shot, owner-confirmed text offer is consumed by the existing queue.
    /// This route cannot accept arbitrary Core commands or run in background.
    pub fn submit_conversation(
        &self,
        approved: conversation_v2::Approved,
        profile: Profile,
    ) -> Result<Task, &'static str> {
        if !profile.limits().llm {
            return Err(conversation_v2::Failure::Restricted.label());
        }
        if !approved.ready() {
            return Err(conversation_v2::Failure::Expired.label());
        }
        self.enqueue(JobKind::Conversation(approved), profile, false)
    }
    fn enqueue(
        &self,
        kind: JobKind,
        profile: Profile,
        background: bool,
    ) -> Result<Task, &'static str> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let (out, events) = mpsc::channel(32);
        let token = self.shutdown.child_token();
        let job = Job {
            kind,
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
                {
                    let (mut tags, _) = socket.accept().unwrap();
                    let mut request = [0; 4096];
                    let n = tags.read(&mut request).unwrap();
                    assert!(request[..n].starts_with(b"GET /api/tags "));
                    let body=serde_json::json!({"models":[{"name":"test:latest","size":42,"digest":"a".repeat(64),"details":{"format":"gguf"}}]}).to_string();
                    write!(
                        tags,
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .unwrap();
                }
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

#[cfg(test)]
mod provider_entry_tests {
    use super::*;
    fn app() -> Assistant {
        Assistant::new(
            rusqlite::Connection::open_in_memory().unwrap(),
            "fixture".into(),
        )
        .unwrap()
    }
    #[test]
    fn conversation_v2_missing_registration_is_unavailable_without_provider_or_local_fallback() {
        let rt = Runtime::with(Ok(app()), Arc::new(|| {}));
        let approved = || {
            conversation_v2::Offer::negotiate(
                2,
                1,
                "5 + 6".into(),
                "fixture-account".into(),
                "fixture-model".into(),
            )
            .unwrap()
            .confirm("fixture-account", "fixture-model", true)
            .unwrap()
        };
        assert!(rt
            .submit_conversation(approved(), Profile::Offline)
            .is_err());
        let mut job = rt
            .submit_conversation(approved(), Profile::Balanced)
            .unwrap();
        assert!(
            matches!(job.events.blocking_recv(), Some(Event::Done(Err(e))) if e == conversation_v2::Failure::Unavailable.label())
        );
        assert!(job.events.blocking_recv().is_none());
        let mut ordinary = rt
            .submit(Source::Keyboard, "5 + 6".into(), Profile::Balanced, false)
            .unwrap();
        assert!(matches!(ordinary.events.blocking_recv(), Some(Event::Part(s)) if s == "11"));
    }
    fn offline_answer(rt: &Runtime, source: Source, q: &str, mode: Mode) -> Vec<Event> {
        let mut t = rt
            .submit_routed(source, q.into(), Profile::Offline, mode, false)
            .unwrap();
        let mut events = vec![];
        while let Some(e) = t.events.blocking_recv() {
            events.push(e)
        }
        events
    }
    #[test]
    fn game_session_bypasses_model_events_rejects_background_and_speech() {
        let rt = Runtime::with(Ok(app()), Arc::new(|| {}));
        let mode = Mode::ChatGpt(crate::Choice {
            registration: "not-connected".into(),
            model: "fixture".into(),
            continue_cloud: true,
        });
        assert!(rt
            .submit_routed(
                Source::Keyboard,
                "/game start".into(),
                Profile::Balanced,
                mode.clone(),
                true
            )
            .is_err());
        let run = |source, q| offline_answer(&rt, source, q, mode.clone());
        assert!(run(Source::Speech, "/game start")
            .iter()
            .any(|e| matches!(e, Event::Done(Err(_)))));
        let start = run(Source::Keyboard, "/game start");
        assert!(start
            .iter()
            .any(|e| matches!(e,Event::Part(s) if s.starts_with("Сессия начата"))));
        assert!(start.iter().any(|e| matches!(e, Event::Done(Ok(())))));
        assert!(start.iter().any(|e| matches!(e, Event::GameState(true))));
        let report = run(Source::Keyboard, "/game stop");
        assert!(report
            .iter()
            .any(|e| matches!(e,Event::Part(s) if s.contains("остановлена"))));
        assert!(report.iter().any(|e| matches!(e, Event::GameState(false))));
        assert!(!start.iter().chain(&report).any(|e| matches!(
            e,
            Event::Actions(_) | Event::PlanInfo(_) | Event::LocalModels(..)
        )));
        assert!(run(Source::Keyboard, "/game status")
            .iter()
            .any(|e| matches!(e,Event::Part(s) if s.contains("не запущена"))));
    }

    #[test]
    fn old_plan_local_math_and_privacy_controls_survive() {
        let rt = Runtime::with(Ok(app()), Arc::new(|| {}));
        let sentinel = Mode::ChatGpt(crate::Choice {
            continue_cloud: false,
            registration: "not-connected".into(),
            model: "fixture".into(),
        });
        let old = offline_answer(&rt, Source::Keyboard, "/plan дата; дата", sentinel.clone());
        assert!(old.iter().any(|e| matches!(e, Event::Done(Ok(())))));
        let plain = offline_answer(&rt, Source::Keyboard, "17 + 3", sentinel.clone());
        assert!(plain.iter().any(|e| matches!(e,Event::Part(v) if v=="20")));
        for (source, q) in [
            (Source::Speech, "/chatgpt login"),
            (Source::Keyboard, "/chatgpt login"),
            (Source::Keyboard, "/cloud test"),
        ] {
            let out = offline_answer(&rt, source, q, sentinel.clone());
            assert!(out.iter().any(|e| matches!(e, Event::Done(Err(_)))));
        }
        assert!(rt
            .submit_routed(
                Source::Keyboard,
                "body".into(),
                Profile::Balanced,
                sentinel,
                true
            )
            .is_err());
    }
    #[test]
    fn reviewed_actions_route_locally_even_with_disconnected_plan() {
        let rt = Runtime::with(Ok(app()), Arc::new(|| {}));
        let mode = Mode::ChatGpt(crate::Choice {
            continue_cloud: false,
            registration: "invalid-fixture".into(),
            model: "fixture".into(),
        });
        let make = "/actions preview дата; таймер на 5 минут";
        assert!(rt
            .submit_routed(
                Source::Keyboard,
                make.into(),
                Profile::Offline,
                Mode::Local,
                true
            )
            .is_err());
        assert!(offline_answer(&rt, Source::Speech, make, mode.clone())
            .iter()
            .any(|e| matches!(e, Event::Done(Err(_)))));
        let events = offline_answer(&rt, Source::Keyboard, make, mode.clone());
        assert!(!events.iter().any(|e| matches!(e, Event::PlanInfo(_))));
        let p = events
            .iter()
            .find_map(|e| {
                if let Event::Actions(Some(v)) = e {
                    Some(v)
                } else {
                    None
                }
            })
            .unwrap();
        let done = offline_answer(&rt, Source::Keyboard, &p.run_command(), mode.clone());
        assert!(done.iter().any(|e| matches!(e, Event::Done(Ok(())))));
        assert!(done
            .iter()
            .any(|e| matches!(e,Event::Part(v) if v.contains("/cancel 1"))));
        let replay = offline_answer(&rt, Source::Keyboard, &p.run_command(), mode);
        assert!(replay.iter().any(|e| matches!(e, Event::Done(Err(_)))));
    }
    #[test]
    #[cfg(windows)]
    fn process_snapshot_runs_only_after_review_and_does_not_send_results_to_provider() {
        let rt = Runtime::with(Ok(app()), Arc::new(|| {}));
        let mode = Mode::ChatGpt(crate::Choice {
            continue_cloud: false,
            registration: "invalid-fixture".into(),
            model: "fixture".into(),
        });
        let run = |source: Source, q: &str| offline_answer(&rt, source, q, mode.clone());
        let make = "/actions preview сводка процессов";
        assert!(run(Source::Speech, make)
            .iter()
            .any(|e| matches!(e, Event::Done(Err(_)))));
        assert!(run(Source::Keyboard, "/plan дата; сводка процессов")
            .iter()
            .any(|e| matches!(e, Event::Done(Err(_)))));
        let hint = run(Source::Keyboard, "сводка процессов");
        assert!(hint
            .iter()
            .any(|e| matches!(e,Event::Part(v) if v.starts_with("Сводка не собрана"))));
        let pending = run(Source::Keyboard, make);
        let receipt = pending
            .iter()
            .find_map(|e| {
                if let Event::Actions(Some(p)) = e {
                    Some(p)
                } else {
                    None
                }
            })
            .unwrap();
        assert!(receipt.scope().contains("только чтение"));
        assert!(!pending
            .iter()
            .any(|e| matches!(e,Event::Part(v) if v.contains("private commit"))));
        let cmd = receipt.run_command();
        assert!(run(Source::Speech, &cmd)
            .iter()
            .any(|e| matches!(e, Event::Done(Err(_)))));
        let confirmed = run(Source::Keyboard, &cmd);
        assert!(confirmed.iter().any(|e| matches!(e, Event::Done(Ok(())))));
        let report = confirmed
            .iter()
            .find_map(|e| {
                if let Event::Part(v) = e {
                    v.contains("private commit").then_some(v)
                } else {
                    None
                }
            })
            .unwrap();
        assert!(
            report.contains("Снимок с ")
                && report.contains("Системный commit")
                && report.contains("Только текущий процесс Aurora")
        );
        assert!(!confirmed
            .iter()
            .any(|e| matches!(e, Event::PlanInfo(_) | Event::LocalModels(..))));
        assert!(run(Source::Keyboard, &cmd)
            .iter()
            .any(|e| matches!(e, Event::Done(Err(_)))));
        let journal = run(Source::Keyboard, "/actions journal");
        let j = journal
            .iter()
            .find_map(|e| {
                if let Event::Part(v) = e {
                    Some(v)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(j.matches(".1.process_summary observed").count(), 1);
        assert!(!j.contains("МиБ") && !j.contains("private commit") && !j.contains(" UTC"));
    }
    #[test]
    fn legacy_utility_control_migrates_locally_without_spawning_or_authorizing_speech() {
        let rt = Runtime::with(Ok(app()), Arc::new(|| {}));
        let mode = Mode::ChatGpt(crate::Choice {
            continue_cloud: false,
            registration: "unregistered".into(),
            model: "fixture".into(),
        });
        for name in ["блокнот", "калькулятор"] {
            let old = format!("запусти {name} CONFIRM");
            let hint = offline_answer(&rt, Source::Keyboard, &old, mode.clone());
            assert!(hint
                .iter()
                .any(|e| matches!(e,Event::Part(v) if v.starts_with("Ничего не запущено:"))));
            assert!(offline_answer(&rt, Source::Speech, &old, mode.clone())
                .iter()
                .any(|e| matches!(e, Event::Done(Err(_)))));
            let p = offline_answer(
                &rt,
                Source::Keyboard,
                &format!("/actions preview запусти {name}"),
                mode.clone(),
            );
            let preview = p
                .iter()
                .find_map(|e| {
                    if let Event::Actions(Some(v)) = e {
                        Some(v)
                    } else {
                        None
                    }
                })
                .unwrap();
            assert!(preview.scope().contains("окно не проверяется"));
            let cancelled = offline_answer(
                &rt,
                Source::Keyboard,
                &preview.cancel_command(),
                mode.clone(),
            );
            assert!(cancelled.iter().any(|e| matches!(e, Event::Done(Ok(())))));
        }
    }
    #[test]
    fn unavailable_credential_store_does_not_break_local_core() {
        let mut a = app();
        a.plan = None;
        let mut s = String::new();
        a.ask(Source::Keyboard, "2 + 3", |p| {
            s.push_str(p);
            true
        })
        .unwrap();
        assert_eq!(s, "5");
        assert!(a
            .ask(Source::Keyboard, "/chatgpt status", |_| true)
            .is_err());
    }
}
