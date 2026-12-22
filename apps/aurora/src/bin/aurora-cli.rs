use aurora_core::{Assistant, Result, Source, HELP};
use std::io::{self, BufRead, Read, Write};
fn main() -> Result<()> {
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
