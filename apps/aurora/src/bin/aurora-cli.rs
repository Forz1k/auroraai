use aurora_core::{Assistant, Result, Source, HELP};
use std::io::{self, BufRead, IsTerminal, Read, Write};
fn main() -> Result<()> {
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
    if arg.as_deref() == Some("--speak") {
        let mut s = String::new();
        io::stdin().take(16384).read_to_string(&mut s)?;
        return Ok(aurora_voice::speak(s.trim())?);
    }
    let mut app = Assistant::open()?;
    let mut source = Source::Keyboard;
    match arg.as_deref() {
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
