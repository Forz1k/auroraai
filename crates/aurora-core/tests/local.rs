use aurora_core::*;
use rusqlite::Connection;
fn ask(a: &mut Assistant, q: &str) -> String {
    let mut result = String::new();
    a.ask(Source::Keyboard, q, |s| {
        result.push_str(s);
        true
    })
    .unwrap();
    result
}
#[test]
fn config() {
    for name in ["", "xx:cloud", "http://host", "bad\n"] {
        assert!(Assistant::new(Connection::open_in_memory().unwrap(), name.into()).is_err())
    }
}
#[test]
fn permissions_and_persistence() {
    let path = std::env::temp_dir().join(format!("aurora-{}-test.db", std::process::id()));
    let open = || Assistant::new(Connection::open(&path).unwrap(), "test".into()).unwrap();
    let mut a = open();
    assert!(a.ask(Source::Speech, "запомни пароль", |_| true).is_err());
    assert!(ask(&mut a, "журнал").contains("denied"));
    assert!(ask(&mut a, "запомни Москва ' DROP TABLE").contains("№1"));
    drop(a);
    let mut a = open();
    assert!(ask(&mut a, "найди мос").contains("Москва"));
    assert!(a.ask(Source::Speech, "/forget 1", |_| true).is_err());
    assert!(ask(&mut a, "память").contains("Москва"));
    for q in ["память", "найди Москва", "журнал", "/forget 1 CONFIRM"] {
        assert!(a.ask(Source::Speech, q, |_| true).is_err());
    }
    assert!(a.ask(Source::Keyboard, "/forget 1", |_| true).is_err());
    ask(&mut a, "/forget 1 CONFIRM");
    assert!(!ask(&mut a, "память").contains("Москва"));
    assert!(!ask(&mut a, "журнал").contains("Москва"));
    assert!(ask(&mut a, "система").contains("ОЗУ"));
    drop(a);
    std::fs::remove_file(path).unwrap()
}
