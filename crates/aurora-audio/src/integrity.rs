use super::Result;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn no_link(p: &Path) -> Result<()> {
    let m = fs::symlink_metadata(p)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err("Reparse point в пакете речи".into());
        }
    }
    if m.is_symlink() {
        return Err("Ссылка в пакете речи".into());
    }
    Ok(())
}

fn inspect(base: &Path, dir: &Path, dlls: bool) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let p = entry?.path();
        if dlls && !p.extension().is_some_and(|s| s.eq_ignore_ascii_case("dll")) {
            continue;
        }
        no_link(&p)?;
        if p.is_dir() && !dlls {
            inspect(base, &p, false)?;
            continue;
        }
        let rel = p
            .strip_prefix(base)?
            .to_str()
            .ok_or("Недопустимый путь")?
            .replace('\\', "/");
        let prefix = if dlls {
            "vosk/"
        } else {
            "vosk-model-small-ru-0.22/"
        };
        let key = format!("{prefix}{rel}");
        if !SUMS
            .lines()
            .any(|line| line.split_once(' ').is_some_and(|(_, path)| path == key))
        {
            return Err(format!("Лишний файл в пакете речи: {rel}").into());
        }
    }
    Ok(())
}

const SUMS: &str = include_str!("sha256.txt");
pub fn verify(dll: &Path, model: &Path) -> Result<()> {
    if dll.file_name() != Some("libvosk.dll".as_ref()) {
        return Err("Ожидается libvosk.dll".into());
    }
    let dir = dll.parent().ok_or("Нужен путь к DLL")?;
    no_link(dir)?;
    no_link(model)?;
    inspect(dir, dir, true)?;
    inspect(model, model, false)?;
    for line in SUMS.lines().filter(|l| !l.is_empty()) {
        let (expected, rel) = line.split_once(' ').ok_or("Manifest")?;
        let (package, file) = rel.split_once('/').ok_or("Manifest")?;
        let path = if package == "vosk" { dir } else { model }.join(file);
        let mut hash = Sha256::new();
        std::io::copy(&mut fs::File::open(path)?, &mut hash)?;
        if format!("{:x}", hash.finalize()) != expected {
            return Err(format!("Ошибка SHA-256: {rel}").into());
        }
    }
    Ok(())
}
