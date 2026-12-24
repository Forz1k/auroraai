//! Conservative project vocabulary. Never guess new names, handles, hostnames or file paths.
const TERMS: &str = include_str!("pronounce-ru.tsv");
fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
fn attached(c: char) -> bool {
    word(c) || matches!(c, '/' | ':' | '@' | '-' | '\\')
}

pub fn russian_terms(input: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    while at < input.len() {
        let start = at;
        let rest = &input[at..];
        if !input[..at]
            .chars()
            .next_back()
            .is_some_and(|c| attached(c) || c == '.')
        {
            for pair in TERMS.lines() {
                let Some((key, value)) = pair.split_once('\t') else {
                    continue;
                };
                if !rest
                    .get(..key.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(key))
                {
                    continue;
                }
                let mut after = rest[key.len()..].chars();
                let next = after.next();
                if next.is_some_and(attached)
                    || (next == Some('.') && after.next().is_some_and(word))
                {
                    continue;
                }
                out.push_str(value);
                at += key.len();
                break;
            }
        }
        if at == start {
            let c = rest.chars().next().unwrap();
            out.push(c);
            at += c.len_utf8();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn curates_speech_without_touching_paths_or_prose() {
        assert_eq!(
            russian_terms("Открыть Visual Studio Code? API и cargo test."),
            "Открыть Вижуал Студио Код? эй пи ай и карго тест."
        );
        let s = r"myChatGPT https://github.com/x C:\Rust\bin some_GitHub Rustacean";
        assert_eq!(russian_terms(s), s);
        assert_eq!(
            russian_terms("Её замок у реки. – GPU!"),
            "Её замок у реки. – джи пи ю!"
        );
    }
}
