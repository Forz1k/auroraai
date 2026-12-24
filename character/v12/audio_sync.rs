//! Renderer-side acknowledged mirror, NOT the owner of the actual audio device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct AudioFrame {
    pub generation: u64, pub sequence: u64, pub position: f64, pub duration: f64,
    pub level: f64, pub kind: u8, pub paused: bool, pub buffering: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome { Applied, Rejected, NoMirror, CancelAtHost }
#[derive(Default)]
pub(super) struct AudioSync {
    pub sent: Option<AudioFrame>,
    pub cancel_pending: Option<u64>,
    wire: u64,
}
impl AudioSync {
    fn send(&mut self, kind: u8, a: AudioFrame, send: &mut impl FnMut(&str)->Result<bool,String>) -> Result<bool,String> {
        self.wire=self.wire.checked_add(1).ok_or("Audio sequence overflow")?;
        send(&format!("AUDIO {kind} {} {} {:.9} {:.9} {:.6}",a.generation,self.wire,a.position,a.duration,a.level))
    }
    pub fn reconcile(&mut self, a: AudioFrame, blocking: bool, mut send: impl FnMut(&str)->Result<bool,String>) -> Result<Outcome,String> {
        if a.kind>=6 {
            let Some(old)=self.sent else { return Ok(Outcome::NoMirror); };
            if old.generation>a.generation { return Ok(Outcome::NoMirror); }
            if old.generation!=a.generation { return Ok(Outcome::Rejected); }
            if a.sequence<=old.sequence { return Ok(Outcome::NoMirror); }
            if !self.send(a.kind,a,&mut send)? {return Ok(Outcome::Rejected);}
            self.sent=None; self.cancel_pending=None;
            return Ok(Outcome::Applied);
        }
        if self.cancel_pending==Some(a.generation) {return Ok(Outcome::NoMirror);}
        if self.sent.is_none() {
            if blocking {return Ok(Outcome::CancelAtHost);}
            if !self.send(0,a,&mut send)? {return Ok(Outcome::Rejected);}
            self.sent=Some(AudioFrame{sequence:0,kind:0,paused:false,buffering:false,..a});
        }
        let old=self.sent.expect("acknowledged start");
        if old.generation>a.generation {return Ok(Outcome::NoMirror);}
        if old.generation!=a.generation {return Ok(Outcome::Rejected);}
        if a.sequence<=old.sequence {return Ok(Outcome::NoMirror);}
        // Commit each acknowledged transition individually. Never commit a rejected
        // terminal, pause, buffer, position or replacement snapshot.
        for (kind,needed) in [(3,old.paused&&!a.paused),(5,old.buffering&&!a.buffering),
            (2,!old.paused&&a.paused),(4,!old.buffering&&a.buffering)] {
            if needed {
                if !self.send(kind,a,&mut send)? {return Ok(Outcome::Rejected);}
                let mut s=self.sent.expect("active mirror");
                match kind {2=>s.paused=true,3=>s.paused=false,4=>s.buffering=true,5=>s.buffering=false,_=>unreachable!()}
                s.position=a.position;s.level=a.level;self.sent=Some(s);
            }
        }
        if !a.paused&&!a.buffering && a.kind!=0 && !self.send(1,a,&mut send)? {return Ok(Outcome::Rejected);}
        self.sent=Some(a);
        Ok(Outcome::Applied)
    }
}

// A bounded queue: only adjacent progress events may be coalesced, and an
// in-flight head must never be replaced. On overflow the caller must explicitly
// rebuild the renderer mirror from the authoritative worker snapshot.
pub(super) fn enqueue(q:&mut std::collections::VecDeque<AudioFrame>,a:AudioFrame,in_flight:bool)->bool {
    if (!in_flight||q.len()>1)&&a.kind==1&&q.back().is_some_and(|b|b.kind==1&&b.generation==a.generation) {
        *q.back_mut().unwrap()=a;return true;
    }
    if q.len()>=256{return false;}
    q.push_back(a);true
}

#[cfg(test)]
mod tests {
    use super::*;
    fn a(kind:u8,sequence:u64)->AudioFrame {AudioFrame{generation:1,sequence,position:if kind==6{4.}else{0.1},duration:4.,level:0.5,kind,paused:kind==2,buffering:kind==4}}
    #[test] fn rejected_terminal_keeps_mirror_and_retry_works(){
        let mut s=AudioSync::default();assert_eq!(s.reconcile(a(0,1),false,|_|Ok(true)).unwrap(),Outcome::Applied);
        let before=s.sent;assert_eq!(s.reconcile(a(6,2),false,|_|Ok(false)).unwrap(),Outcome::Rejected);assert_eq!(s.sent,before);
        assert_eq!(s.reconcile(a(6,2),false,|_|Ok(true)).unwrap(),Outcome::Applied);assert!(s.sent.is_none());
    }
    #[test] fn rejected_start_pause_buffer_position_and_replacement_are_atomic(){
        let mut s=AudioSync::default();assert_eq!(s.reconcile(a(0,1),false,|_|Ok(false)).unwrap(),Outcome::Rejected);assert!(s.sent.is_none());
        s.reconcile(a(0,1),false,|_|Ok(true)).unwrap();let before=s.sent;
        for k in [1,2,4] {assert_eq!(s.reconcile(a(k,2),false,|_|Ok(false)).unwrap(),Outcome::Rejected);assert_eq!(s.sent,before);}
        let mut other=a(0,3);other.generation=2;assert_eq!(s.reconcile(other,false,|_|panic!("must not invent cancel")).unwrap(),Outcome::Rejected);assert_eq!(s.sent,before);
    }
    #[test] fn partial_ack_is_retained_and_retry_does_not_repeat_pause_transition(){
        let mut s=AudioSync::default();s.reconcile(a(0,1),false,|_|Ok(true)).unwrap();let mut both=a(2,2);both.buffering=true;
        let mut n=0;assert_eq!(s.reconcile(both,false,|_|{n+=1;Ok(n==1)}).unwrap(),Outcome::Rejected);
        assert!(s.sent.unwrap().paused);assert!(!s.sent.unwrap().buffering);assert_eq!(s.sent.unwrap().sequence,1);
        let mut cmds=Vec::new();assert_eq!(s.reconcile(both,false,|c|{cmds.push(c.to_owned());Ok(true)}).unwrap(),Outcome::Applied);assert_eq!(cmds.len(),1);assert!(cmds[0].starts_with("AUDIO 4 "));
    }
    #[test] fn cancellation_and_short_session_need_no_frame(){
        let mut s=AudioSync::default();let mut q=std::collections::VecDeque::new();assert!(enqueue(&mut q,a(0,1),false));assert!(enqueue(&mut q,a(6,2),false));
        while let Some(e)=q.pop_front(){assert_eq!(s.reconcile(e,false,|_|Ok(true)).unwrap(),Outcome::Applied);}assert!(s.sent.is_none());
        assert_eq!(s.reconcile(a(0,3),true,|_|panic!("blocked start")).unwrap(),Outcome::CancelAtHost);
        s.reconcile(a(0,3),false,|_|Ok(true)).unwrap();s.cancel_pending=Some(1);assert_eq!(s.reconcile(a(1,4),true,|_|panic!("pending cancel")).unwrap(),Outcome::NoMirror);
        assert_eq!(s.reconcile(a(7,5),true,|_|Ok(true)).unwrap(),Outcome::Applied);assert!(s.sent.is_none());
    }
    #[test] fn queue_keeps_lifecycle_and_inflight_head(){
        let mut q=std::collections::VecDeque::new();for k in [0,1,1,2,3,6]{let n=q.len() as u64+1;assert!(enqueue(&mut q,a(k,n),false));}assert_eq!(q.iter().map(|x|x.kind).collect::<Vec<_>>(),vec![0,1,2,3,6]);
        q.clear();assert!(enqueue(&mut q,a(1,1),false));assert!(enqueue(&mut q,a(1,2),true));assert_eq!(q.len(),2);
        for i in 2..256 {assert!(enqueue(&mut q,a(2,i as u64+1),true));}assert!(!enqueue(&mut q,a(6,999),true));assert_eq!(q.len(),256);
    }
}
