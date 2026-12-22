//! Small bounded fragments for streaming speech. Preserve decimals, Latin and Cyrillic initials,
//! abbreviations, and closing punctuation even across token boundaries.
#[derive(Default)]
pub struct Sentences(String);

fn abbreviation(before: &str) -> bool {
    let word = before
        .rsplit(|c: char| !c.is_alphabetic())
        .next()
        .unwrap_or("");
    (word.chars().count() == 1 && word.starts_with(char::is_uppercase))
        || ["г", "ул", "стр", "рис", "им", "т", "д", "п", "напр"]
            .contains(&word.to_lowercase().as_str())
}
fn cut(buf: &str, last: bool) -> Option<usize> {
    let mut it = buf.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let end = i + c.len_utf8();
        if c == '\n' || i >= 1024 || (i >= 480 && c.is_whitespace()) {
            return Some(end);
        }
        if !matches!(c, '!' | '?' | '.' | '…') {
            continue;
        }
        let mut stop = end;
        let mut count = 1;
        while let Some(&(j, cc)) = it.peek() {
            if j >= 1024 {
                return Some(j);
            }
            if matches!(cc, '!' | '?' | '.' | '…') {
                it.next();
                stop = j + cc.len_utf8();
                count += 1;
            } else {
                break;
            }
        }
        if count == 1 && c == '.' && abbreviation(&buf[..i]) {
            continue;
        }
        while let Some(&(j, cc)) = it.peek() {
            if j >= 1024 {
                return Some(j);
            }
            if matches!(cc, '»' | '”' | '"' | ')' | ']') {
                it.next();
                stop = j + cc.len_utf8();
            } else {
                break;
            }
        }
        if it.peek().is_some_and(|(_, next)| next.is_whitespace()) {
            return Some(stop);
        }
    }
    (last && !buf.is_empty()).then_some(buf.len())
}
impl Sentences {
    pub fn push(&mut self, text: &str, last: bool) -> Vec<String> {
        let mut out = vec![];
        // Incremental bounded appends avoid copying an entire long upstream delta to the buffer.
        let mut stream = text;
        loop {
            let mut n = stream.len().min(1024);
            while n > 0 && !stream.is_char_boundary(n) {
                n -= 1;
            }
            self.0.push_str(&stream[..n]);
            stream = &stream[n..];
            while let Some(n) = cut(&self.0, last && stream.is_empty()) {
                let piece: String = self.0.drain(..n).collect();
                if !piece.trim().is_empty() {
                    out.push(piece.trim().to_owned());
                }
            }
            if stream.is_empty() {
                return out;
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decimal_and_streaming() {
        let mut s = Sentences::default();
        assert!(s.push("Число 3.", false).is_empty());
        assert_eq!(s.push("14. Второе", false), ["Число 3.14."]);
        assert_eq!(s.push("!", true), ["Второе!"]);
    }
    #[test]
    fn russian_initials_abbreviations_and_quotes() {
        let mut s = Sentences::default();
        assert!(
            s.push("Голос А. С. Пушкина в г. Москве. «Готово?", false)
                .len()
                == 1
        );
        assert!(s.push("!", false).is_empty());
        assert_eq!(
            s.push("» Вот GPU. Теперь API.", true),
            ["«Готово?!»", "Вот GPU.", "Теперь API."]
        );
    }
    #[test]
    fn bounded_unicode_and_reuse() {
        let mut s = Sentences::default();
        let text = "а🦉".repeat(9000);
        let parts = s.push(&text, true);
        assert!(parts.iter().all(|p| p.len() <= 1030));
        assert_eq!(parts.concat(), text);
        assert_eq!(s.push("Всё.", true), ["Всё."]);
    }
    #[test]
    fn punctuation_and_quotes_cannot_bypass_fragment_limit() {
        for unit in ["…", "!", "»"] {
            let text = format!("?{}", unit.repeat(9000));
            let mut s = Sentences::default();
            let parts = s.push(&text, true);
            assert!(parts.iter().all(|p| p.len() <= 1030));
            assert_eq!(parts.concat(), text);
        }
    }

    #[test]
    fn chunk_boundaries_dont_change_short_sentences() {
        let text = "Он сказал: «Да?!» В 3.14, у А. В. Даля. Всё!";
        let expected = ["Он сказал: «Да?!»", "В 3.14, у А. В. Даля.", "Всё!"];
        for i in text.char_indices().map(|(i, _)| i) {
            let mut s = Sentences::default();
            let mut parts = s.push(&text[..i], false);
            parts.extend(s.push(&text[i..], true));
            assert_eq!(parts, expected, "split {i}");
        }
    }
}
