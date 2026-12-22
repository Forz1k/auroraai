//! Typed requests only. A host must grant each capability individually.
pub mod loopback;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    NexoraStats,
    TeachAppTomorrow,
    Volley26NextMatch,
}
pub trait Connector {
    fn capability(&self) -> Request;
    fn read(&self) -> std::io::Result<String>;
}
pub fn dispatch(
    grants: &[Request],
    request: Request,
    service: &dyn Connector,
) -> std::io::Result<String> {
    if !grants.contains(&request) || service.capability() != request {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    service.read()
}
#[test]
fn scoped() {
    struct Stats;
    impl Connector for Stats {
        fn capability(&self) -> Request {
            Request::NexoraStats
        }
        fn read(&self) -> std::io::Result<String> {
            Ok("test".into())
        }
    }
    use Request::*;
    assert!(dispatch(&[], NexoraStats, &Stats).is_err());
    for request in [TeachAppTomorrow, Volley26NextMatch] {
        assert!(dispatch(&[request], request, &Stats).is_err())
    }
    assert_eq!(
        dispatch(&[NexoraStats], NexoraStats, &Stats).unwrap(),
        "test"
    );
}
