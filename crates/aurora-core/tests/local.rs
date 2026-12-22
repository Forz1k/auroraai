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

#[test]
fn project_memory_stays_out_of_legacy_recall_chat_context_and_voice() {
    let mut a = Assistant::new(Connection::open_in_memory().unwrap(), "test".into()).unwrap();
    ask(&mut a, "/project номер=наследие");
    ask(&mut a, "/work set проект номер=закрытаямаракуйя");
    assert!(ask(&mut a, "/work get проект номер").contains("закрытаямаракуйя"));
    assert_eq!(ask(&mut a, "/recall закрытаямаракуйя"), "Нет совпадений");
    assert!(!ask(&mut a, "/export CONFIRM").contains("закрытаямаракуйя"));
    assert!(!ask(&mut a, "журнал").contains("закрытаямаракуйя"));
    assert!(ask(&mut a, "/recall наследие").contains("наследие"));
    ask(&mut a, "/voice both CONFIRM");
    for q in [
        "/work get проект номер",
        "/work set проект другой=запись",
        "/work export проект CONFIRM",
    ] {
        assert!(a.ask(Source::Speech, q, |_| true).is_err());
    }
    assert!(a
        .ask(
            Source::Keyboard,
            "/work set проект password=sensitive",
            |_| true
        )
        .is_err());
    assert!(a
        .ask(Source::Keyboard, "/plan дата; /work list проект", |_| true)
        .is_err());
    assert!(ask(&mut a, "/work list проект").contains("#1 номер"));
}

#[test]
fn action_receipt_is_ephemeral_but_created_timer_survives_reopen_and_revocation() {
    let path = std::env::temp_dir().join(format!("aurora-plan-{}.db", uuid::Uuid::new_v4()));
    let open = || Assistant::new(Connection::open(&path).unwrap(), "fixture".into()).unwrap();
    let mut a = open();
    let p = ask(&mut a, "/actions preview дата; таймер на 5 минут");
    let run = p
        .lines()
        .find(|line| line.starts_with("/actions run "))
        .unwrap();
    assert!(ask(&mut a, run).contains("/cancel 1"));
    drop(a);
    let mut b = open();
    assert!(b.ask(Source::Keyboard, run, |_| true).is_err());
    assert!(ask(&mut b, "таймеры").contains("Таймер завершён"));
    assert!(ask(&mut b, "/cancel 1").contains("отменён"));
    drop(b);
    let c = Connection::open(&path).unwrap();
    assert!(aurora_core::local::due(&c).unwrap().is_empty());
    drop(c);
    std::fs::remove_file(path).unwrap();
}
