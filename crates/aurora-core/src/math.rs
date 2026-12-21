fn number(s: &str) -> Option<i64> {
    [
        "ноль",
        "один",
        "два",
        "три",
        "четыре",
        "пять",
        "шесть",
        "семь",
        "восемь",
        "девять",
        "десять",
    ]
    .iter()
    .position(|&n| n == s)
    .map(|v| v as i64)
    .or_else(|| s.parse().ok())
}
pub fn calculate(q: &str) -> Option<String> {
    let expr = q.strip_prefix("ответь по-русски ").unwrap_or(q);
    let expr = expr.strip_prefix("сколько будет ").unwrap_or(expr);
    let mut words = expr.split_whitespace();
    let a = number(words.next()?)?;
    let op = words.next()?;
    let b = number(words.next()?)?;
    if words.next().is_some() {
        return None;
    }
    let value = match op {
        "плюс" | "+" => a.checked_add(b),
        "минус" | "-" => a.checked_sub(b),
        "умножить" | "*" => a.checked_mul(b),
        _ => return None,
    };
    Some(
        value
            .map(|v| v.to_string())
            .unwrap_or_else(|| "Переполнение целого числа".into()),
    )
}
#[test]
fn arithmetic() {
    assert_eq!(
        calculate("ответь по-русски сколько будет два плюс три").as_deref(),
        Some("5")
    );
    assert_eq!(calculate("100 - 70").unwrap(), "30");
    assert!(calculate("1 + 2 * 3").is_none());
    assert!(calculate("9223372036854775807 + 1")
        .unwrap()
        .contains("Переполнение"));
}
