use aurora_voice::*;
use std::{
    fs,
    io::Write,
    io::{self, BufRead},
    path::Path,
    time::Instant,
};

const PHRASES:[&str;12]=[
"Привет! Я Аврора. Чем могу помочь?",
"Сегодня утром в городе ожидается небольшой дождь. К полудню облака рассеются, так что прогулку лучше перенести на вторую половину дня. Если решишь идти пешком, возьми зонт.",
"Кольцевой буфер хранит последние отсчёты сигнала. Когда запись доходит до конца, она продолжается с начала массива.",
"Встреча назначена на 24 марта 2027 года в 15:45. Сумма заказа 1 235 рублей.",
"Открой Microsoft Edge и найди документацию Rust на GitHub.",
"Как прошёл твой день? Хочешь немного отдохнуть?",
"Кофе готов. По крайней мере, в теории. Осталось подключить кофеварку.",
"Внимание! При удалении этой папки можно потерять важные документы.",
"Ты уже многое сделал. Давай переведём дух и попробуем ещё раз.",
"Готово.",
"Хотя ветер, налетевший с залива, почти заглушал шелест листвы, сквозь шум всё ещё различался далёкий звон.",
"Запусти cargo test и проверь, что все unit tests прошли успешно."
];

fn export(dir: &Path, p: &Profile) -> io::Result<()> {
    fs::create_dir(dir)?;
    let mut out = fs::File::create(dir.join("comparison.csv"))?;
    writeln!(out, "voice,rate,pitch,phrase,bytes,render_us,repeat_us")?;
    for (i, s) in PHRASES.iter().enumerate() {
        let start = Instant::now();
        let data = render(p, s)?;
        let first = start.elapsed().as_micros();
        let now = Instant::now();
        let repeat = render(p, s)?;
        let second = now.elapsed().as_micros();
        if repeat != data {
            return Err(io::Error::other("repeat differs"));
        }
        fs::write(dir.join(format!("{:02}.wav", i + 1)), &data)?;
        writeln!(
            out,
            "{:?},{},{},{},{},{},{}",
            p.voice,
            p.rate,
            p.pitch,
            i + 1,
            data.len(),
            first,
            second
        )?;
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let _installed_lease = aurora_layout::hold_or_exit();
    match std::env::args().nth(1).as_deref() {
        Some("--voice-a-preview") | Some("--voice-a-verify") => {
            let args: Vec<_> = std::env::args_os().skip(1).collect();
            if args.len() != 4 {
                return Err(io::Error::other(
                    "Usage: --voice-a-preview DIRECTORY STYLE 01|02|03",
                ));
            }
            let style = args[2].to_str().unwrap_or("");
            let phrase = args[3].to_str().unwrap_or("");
            if args[0] == "--voice-a-verify" {
                voice_a_preview::checked(Path::new(&args[1]), style, phrase)?;
                println!("VERIFIED_NOT_PLAYED");
                return Ok(());
            }
            return voice_a_preview::play(Path::new(&args[1]), style, phrase);
        }
        Some("--voice-a-enroll") => {
            let args: Vec<_> = std::env::args_os().skip(2).collect();
            if args.len() != 4 || args[3] != "CONFIRM" {
                return Err(io::Error::other(
                    "Usage: --voice-a-enroll LOCAL_PYTHON_DIR MODEL_PT SPEECH_DIR_OR_DASH CONFIRM",
                ));
            }
            let speech = if args[2] == "-" {
                None
            } else {
                Some(Path::new(&args[2]))
            };
            return prosody::enroll(Path::new(&args[0]), Path::new(&args[1]), speech);
        }
        Some("--voice-a-disconnect") => {
            if std::env::args().nth(2).as_deref() != Some("CONFIRM") {
                return Err(io::Error::other("Usage: --voice-a-disconnect CONFIRM"));
            }
            return prosody::disconnect();
        }
        Some("--voice-a-status") => {
            println!("{}", prosody::offer()?.label);
            return Ok(());
        }
        Some("--prosody-service") | Some("--prosody-render-service") => {
            let silent = std::env::args().nth(1).as_deref() == Some("--prosody-render-service");
            let digest = std::env::args()
                .nth(2)
                .ok_or_else(|| io::Error::other("Receipt required"))?;
            return prosody::service(&digest, silent);
        }
        Some("--service") => return service::service(false),
        Some("--render-service") => return service::service(true),
        Some("--purge") => {
            return disk::Disk::open(&home()?, 32 << 20)
                .and_then(|d| d.purge())
                .map_err(|e| io::Error::other(e.to_string()))
        }
        _ => {}
    }
    let list = voices()?;
    for (i, v) in list.iter().enumerate() {
        println!("{} · {v}", i + 1)
    }
    if let Some(dir) = std::env::args().nth(1) {
        let n = std::env::args()
            .nth(2)
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1);
        let voice = list
            .get(n.saturating_sub(1))
            .ok_or_else(|| io::Error::other("voice unavailable"))?
            .clone();
        return export(
            Path::new(&dir),
            &Profile {
                voice,
                ..Default::default()
            },
        );
    }
    let mut p = Profile::load();
    for (i, s) in PHRASES.iter().enumerate() {
        println!("{} · {s}", i + 1)
    }
    println!("v N голос | r темп -40..60 | p тон -30..30 | 1..12 фраза | t текст | a N все голоса\n* избранное | + N оценка 1..5 | l журнал | s сохранить | c очистить кэш | q выход");
    let mut input = io::stdin().lock().lines();
    loop {
        println!("{p:?} · {} Б кэша", bytes());
        let Some(line) = input.next() else { break };
        let line = line?;
        let (cmd, arg) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let n = arg.parse::<usize>().unwrap_or_default();
        let idx = n.wrapping_sub(1);
        let result = match cmd {
            "v" if idx < list.len() => {
                p.voice = list[idx].clone();
                continue;
            }
            "r" | "p" => {
                if let Ok(x) = arg.parse() {
                    match cmd {
                        "r" if (-40..=60).contains(&x) => p.rate = x,
                        "p" if (-30..=30).contains(&x) => p.pitch = x,
                        _ => println!("Вне диапазона"),
                    }
                }
                continue;
            }
            "t" => play(&p, arg),
            "a" if idx < 12 => {
                for v in &list {
                    println!("{v}");
                    if let Err(e) = play(
                        &Profile {
                            voice: v.clone(),
                            ..p.clone()
                        },
                        PHRASES[idx],
                    ) {
                        eprintln!("{e}")
                    }
                }
                continue;
            }
            "*" | "+" if cmd == "*" || (1..=5).contains(&n) => {
                fs::create_dir_all(home()?)?;
                let mut out = fs::OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open(home()?.join("reviews.txt"))?;
                let mark = if cmd == "*" {
                    "★".to_string()
                } else {
                    n.to_string()
                };
                writeln!(out, "{mark} {p:?}")
            }
            "l" => {
                println!(
                    "{}",
                    fs::read_to_string(home()?.join("reviews.txt")).unwrap_or_default()
                );
                continue;
            }
            "s" => p.save(),
            "c" => {
                clear();
                continue;
            }
            "q" => break,
            _ => {
                if let Some(s) = cmd
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| PHRASES.get(i.wrapping_sub(1)))
                {
                    play(&p, s)
                } else {
                    println!("Команда не распознана");
                    continue;
                }
            }
        };
        if let Err(e) = result {
            eprintln!("{e}")
        }
    }
    Ok(())
}
