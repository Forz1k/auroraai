use aurora_core::{Assistant, Result, Source, HELP};
use std::io::{self, BufRead, IsTerminal, Read, Write};
fn game_console() -> Result<()> {
    use aurora_core::local::game::{is_command, Session};
    if !io::stdin().is_terminal() {
        return Err(
            "Игровая диагностика требует интерактивного терминала; ввод из конвейера запрещён."
                .into(),
        );
    }
    let mut session = Session::default();
    let mut input = io::stdin().lock();
    println!(
        "{} Выход: exit.",
        session.command(Source::Keyboard, "/game help")?
    );
    loop {
        print!("game> ");
        io::stdout().flush()?;
        let mut line = String::new();
        let n = Read::by_ref(&mut input).take(72).read_line(&mut line)?;
        if n == 0 {
            break;
        }
        if n >= 72 {
            return Err("Слишком длинная команда; игровая сессия закрыта.".into());
        }
        let cmd = line.trim();
        if cmd.eq_ignore_ascii_case("exit") {
            break;
        }
        if cmd.is_empty() {
            continue;
        }
        let q = if is_command(cmd) {
            cmd.to_owned()
        } else {
            format!("/game {cmd}")
        };
        match session.command(Source::Keyboard, &q) {
            Ok(msg) => println!("{msg}"),
            Err(e) => eprintln!("{e}"),
        }
    }
    Ok(())
}
fn main() -> Result<()> {
    let _installed_lease = aurora_layout::hold_or_exit();
    if let Some(code) = aurora_vision::dispatch_worker() {
        std::process::exit(code)
    }
    let supplied = std::env::args_os().skip(1).collect::<Vec<_>>();
    if supplied.first().is_some_and(|s| s == "--ocr-file") {
        if supplied.len() != 3 {
            return Err("Использование: aurora-cli --ocr-file rus|eng ПОЛНЫЙ_ПУТЬ.png".into());
        }
        let lang =
            aurora_vision::Lang::parse(supplied[1].to_str().unwrap_or("")).unwrap_or_else(|e| {
                eprintln!("{}", e.message());
                std::process::exit(e as i32)
            });
        match aurora_vision::file(
            std::path::Path::new(&supplied[2]),
            lang,
            &std::sync::atomic::AtomicBool::new(false),
        ) {
            Ok(s) => {
                println!("{}", if s.is_empty() { "NO_TEXT" } else { &s });
                return Ok(());
            }
            Err(e) => {
                eprintln!("{}", e.message());
                std::process::exit(e as i32)
            }
        }
    }
    let arg = std::env::args().nth(1);
    if arg.as_deref() == Some("--game") {
        if supplied.len() != 1 {
            return Err("Использование: aurora-cli --game".into());
        }
        return game_console();
    }
    if arg
        .as_deref()
        .is_some_and(aurora_core::local::game::is_command)
        || (arg.as_deref() == Some("--plan")
            && supplied
                .get(2)
                .and_then(|v| v.to_str())
                .is_some_and(aurora_core::local::game::is_command))
    {
        return Err(
            "Для игровой сессии запусти aurora-cli --game в интерактивном терминале.".into(),
        );
    }
    if arg.as_deref() == Some("--speak") {
        let mut s = String::new();
        io::stdin().take(16384).read_to_string(&mut s)?;
        return Ok(aurora_voice::speak(s.trim())?);
    }
    let mut app = Assistant::open()?;
    let mut source = Source::Keyboard;
    match arg.as_deref() {
        Some("--plan-sse-check") => {
            if supplied.len() != 2 {
                return Err("Использование: aurora-cli --plan-sse-check <модель>. Отправляется только фиксированный синтетический запрос.".into());
            }
            let model = supplied[1].to_str().ok_or("Недопустимая модель")?;
            println!("{}", app.check_fixed_stream(Source::Keyboard, model)?);
            return Ok(());
        }
        Some("--plan") => {
            let args = std::env::args().skip(2).collect::<Vec<_>>();
            if args.len() != 2 {
                return Err("Использование: aurora-cli --plan <модель> <текст>".into());
            }
            app.ask_plan(&args[0], &args[1], |s| {
                print!("{s}");
                io::stdout().flush().is_ok()
            })?;
            println!();
            return Ok(());
        }
        Some("--check") => {
            println!("OK · {} · {}", app.model(), aurora_core::system()?);
            return Ok(());
        }
        Some("--speech") => source = Source::Speech,
        Some("--help") => {
            println!("{HELP}");
            return Ok(());
        }
        Some(q) => {
            app.ask(source, q, |s| {
                print!("{s}");
                io::stdout().flush().is_ok()
            })?;
            println!();
            return Ok(());
        }
        None => eprintln!("{HELP}"),
    }
    for line in io::stdin().lock().lines() {
        let q = line?;
        if aurora_core::local::game::is_command(&q)
            && source == Source::Keyboard
            && !io::stdin().is_terminal()
        {
            eprintln!("Игровая диагностика требует интерактивного терминала.");
            continue;
        }
        if aurora_core::local::actions::is_command(&q)
            && source == Source::Keyboard
            && !io::stdin().is_terminal()
        {
            eprintln!("Для планов открой интерактивный терминал: ввод из конвейера запрещён.");
            continue;
        }
        if let Err(e) = app.ask(source, &q, |s| {
            print!("{s}");
            io::stdout().flush().is_ok()
        }) {
            eprintln!("{e}")
        }
        println!();
    }
    Ok(())
}
