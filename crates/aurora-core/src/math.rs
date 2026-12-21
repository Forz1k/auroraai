type Math<T> = Result<T, &'static str>;
const INVALID: &str = "Проверьте выражение";
const OVERFLOW: &str = "Переполнение числа";
#[derive(Clone, Copy)]
enum Number {
    Int(i64),
    Real(f64),
}
impl Number {
    fn f(self) -> f64 {
        match self {
            Self::Int(i) => i as f64,
            Self::Real(v) => v,
        }
    }
    fn calc(self, op: u8, b: Self) -> Math<Self> {
        if let (Self::Int(a), Self::Int(b)) = (self, b) {
            if op != b'/' {
                return match op {
                    b'+' => a.checked_add(b),
                    b'-' => a.checked_sub(b),
                    _ => a.checked_mul(b),
                }
                .map(Self::Int)
                .ok_or(OVERFLOW);
            }
        }
        let (a, b) = (self.f(), b.f());
        if op == b'/' && b == 0.0 {
            return Err("Деление на ноль");
        }
        let result = match op {
            b'+' => a + b,
            b'-' => a - b,
            b'*' => a * b,
            _ => a / b,
        };
        if !result.is_finite() {
            return Err(OVERFLOW);
        }
        Ok(Self::Real(result))
    }
    fn render(self) -> String {
        match self {
            Self::Int(n) => n.to_string(),
            Self::Real(v) if v.abs() < 1e-10 && v != 0. => format!("{v:e}"),
            Self::Real(v) => format!("{v:.10}")
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_string(),
        }
    }
}
struct Expr<'a>(&'a str);
impl Expr<'_> {
    fn eat(&mut self, c: char) -> bool {
        self.0 = self.0.trim_start();
        if let Some(rest) = self.0.strip_prefix(c) {
            self.0 = rest;
            true
        } else {
            false
        }
    }
    fn atom(&mut self, d: usize) -> Math<Number> {
        if d > 24 {
            return Err("Слишком много скобок");
        }
        let neg = self.eat('-');
        let mut n = if self.eat('(') {
            let v = self.sum(d + 1)?;
            if !self.eat(')') {
                return Err(INVALID);
            }
            v
        } else {
            let len = self
                .0
                .bytes()
                .take_while(|b| b.is_ascii_digit() || *b == b'.')
                .count();
            let (literal, rest) = self.0.split_at(len);
            self.0 = rest;
            if literal.is_empty() {
                return Err(INVALID);
            }
            if literal.contains('.') {
                Number::Real(literal.parse().map_err(|_| INVALID)?)
            } else {
                Number::Int(literal.parse().map_err(|_| OVERFLOW)?)
            }
        };
        if neg {
            n = n.calc(b'*', Number::Int(-1))?
        }
        if self.eat('%') {
            n = n.calc(b'/', Number::Int(100))?
        }
        if !n.f().is_finite() {
            return Err(OVERFLOW);
        }
        Ok(n)
    }
    fn product(&mut self, d: usize) -> Math<Number> {
        let mut n = self.atom(d)?;
        loop {
            let op = if self.eat('*') {
                b'*'
            } else if self.eat('/') {
                b'/'
            } else {
                return Ok(n);
            };
            n = n.calc(op, self.atom(d)?)?
        }
    }
    fn sum(&mut self, d: usize) -> Math<Number> {
        let mut n = self.product(d)?;
        loop {
            let op = if self.eat('+') {
                b'+'
            } else if self.eat('-') {
                b'-'
            } else {
                return Ok(n);
            };
            n = n.calc(op, self.product(d)?)?
        }
    }
}
fn unit(s: &str) -> Option<(u8, f64)> {
    Some(match s {
        "мм" => (0, 0.001),
        "см" => (0, 0.01),
        "м" | "метра" | "метров" => (0, 1.),
        "км" | "километра" | "километров" => (0, 1000.),
        "г" | "граммов" => (1, 1.),
        "кг" | "килограммов" => (1, 1000.),
        "т" => (1, 1e6),
        "с" | "секунд" => (2, 1.),
        "мин" | "минут" => (2, 60.),
        "ч" | "часов" => (2, 3600.),
        "мл" => (3, 1.),
        "л" => (3, 1000.),
        "м/с" => (4, 1.),
        "км/ч" => (4, 1. / 3.6),
        _ => return None,
    })
}
pub fn calculate(q: &str) -> Option<String> {
    let s = q.strip_prefix("ответь по-русски ").unwrap_or(q);
    let s = [
        "сколько будет ",
        "сколько ",
        "посчитай ",
        "вычисли ",
        "переведи ",
    ]
    .iter()
    .find_map(|p| s.strip_prefix(p))
    .unwrap_or(s);
    let s = s
        .replace(',', ".")
        .replace('×', "*")
        .replace('÷', "/")
        .replace("умножить на", "*")
        .replace("разделить на", "/")
        .replace("процентов от", "% *")
        .replace("процента от", "% *")
        .replace("% от", "% *");
    let words = s
        .split_whitespace()
        .map(|w| match w {
            "ноль" => "0",
            "один" | "одна" => "1",
            "два" | "две" => "2",
            "три" => "3",
            "четыре" => "4",
            "пять" => "5",
            "шесть" => "6",
            "семь" => "7",
            "восемь" => "8",
            "девять" => "9",
            "десять" => "10",
            "плюс" => "+",
            "минус" => "-",
            "умножить" => "*",
            "разделить" => "/",
            _ => w,
        })
        .collect::<Vec<_>>();
    if let [raw, a, "в", b] = words.as_slice() {
        let n = raw.parse::<f64>().ok()?;
        let (kind, f) = unit(a)?;
        let (to, t) = unit(b)?;
        let result = n * f / t;
        return Some(if kind != to || !result.is_finite() {
            "Несовместимые единицы или число".into()
        } else {
            format!("{} {}", Number::Real(result).render(), b)
        });
    }
    let s = words.join(" ");
    if s.is_empty()
        || !s.bytes().any(|b| b.is_ascii_digit())
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || b" +-*/().%".contains(&b))
    {
        return None;
    }
    let mut expr = Expr(&s);
    Some(match expr.sum(0) {
        Ok(v) if expr.0.trim().is_empty() => v.render(),
        Ok(_) => INVALID.into(),
        Err(msg) => msg.into(),
    })
}
#[test]
fn arithmetic() {
    for (q, a) in [
        ("ответь по-русски сколько будет два плюс три", "5"),
        ("100 - 70", "30"),
        ("1 + 2 * 3", "7"),
        ("(1+2)*3", "9"),
        ("12,5% от 200", "25"),
        ("5 процентов от 60", "3"),
        ("2 км в м", "2000 м"),
        ("72 км/ч в м/с", "20 м/с"),
        ("1/(5-5)", "Деление на ноль"),
    ] {
        assert_eq!(calculate(q).unwrap(), a, "{q}")
    }
    assert!(calculate("9223372036854775807 + 1")
        .unwrap()
        .contains("Переполнение"));
    assert!(calculate("2 м в кг").unwrap().contains("Несовместимые"));
    assert!(calculate("2 + текст").is_none());
    assert!(calculate(&format!("{}1", "(".repeat(8190)))
        .unwrap()
        .contains("скобок"));
}
