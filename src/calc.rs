//! The calculator answer: "12*7+3" shows "= 87" as the top result, as
//! Spotlight does. A small recursive-descent parser: + - * / % ^, brackets,
//! implicit multiplication ("2pi", "3(4+1)"), and common functions.

/// The value of `s` if it's a sum worth answering: it must have an operator
/// or a function in it (a bare number isn't a question).
pub fn answer(s: &str) -> Option<f64> {
    let t: String = s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
    let t = t.replace('×', "*").replace('÷', "/").replace("**", "^").replace(',', "");
    if t.is_empty() {
        return None;
    }
    let has_op = t.chars().skip(1).any(|c| "+-*/^%(!".contains(c)) || FUNCTIONS.iter().any(|(n, _)| t.contains(n)) || t.contains("pi");
    if !has_op {
        return None;
    }
    let mut p = Parser { s: t.as_bytes(), i: 0 };
    let v = p.expr()?;
    (p.i == p.s.len() && v.is_finite()).then_some(v)
}

/// How the answer reads: up to 10 significant digits, thousands grouped.
pub fn format(v: f64) -> String {
    if v != 0.0 && (v.abs() >= 1e15 || v.abs() < 1e-9) {
        return format!("{v:e}");
    }
    let digits = (10 - (v.abs().log10().floor() as i32 + 1)).clamp(0, 10) as usize;
    let s = format!("{:.*}", digits, v);
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    let (sign, s) = s.strip_prefix('-').map(|r| ("-", r)).unwrap_or(("", &s));
    let (int, frac) = s.split_once('.').map(|(a, b)| (a, Some(b))).unwrap_or((s, None));
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    match frac {
        Some(f) => format!("{sign}{grouped}.{f}"),
        None => format!("{sign}{grouped}"),
    }
}

const FUNCTIONS: [(&str, fn(f64) -> f64); 9] = [
    ("sqrt", f64::sqrt),
    ("sin", |x| x.to_radians().sin()),
    ("cos", |x| x.to_radians().cos()),
    ("tan", |x| x.to_radians().tan()),
    ("ln", f64::ln),
    ("log", f64::log10),
    ("abs", f64::abs),
    ("round", f64::round),
    ("exp", f64::exp),
];

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        loop {
            if self.eat(b'+') {
                v += self.term()?;
            } else if self.eat(b'-') {
                v -= self.term()?;
            } else {
                return Some(v);
            }
        }
    }

    fn term(&mut self) -> Option<f64> {
        let mut v = self.unary()?;
        loop {
            if self.eat(b'*') {
                v *= self.unary()?;
            } else if self.eat(b'/') {
                v /= self.unary()?;
            } else if self.peek() == Some(b'%') && !self.percent_ends() {
                self.i += 1;
                v %= self.unary()?;
            } else if matches!(self.peek(), Some(b'(' | b'a'..=b'z')) {
                // Implicit multiplication: 2pi, 3(4+1), 2sqrt(9).
                v *= self.unary()?;
            } else {
                return Some(v);
            }
        }
    }

    /// "50%" at the end or before an operator is a percentage, not modulo.
    fn percent_ends(&self) -> bool {
        !matches!(self.s.get(self.i + 1), Some(b'0'..=b'9' | b'.' | b'(' | b'a'..=b'z'))
    }

    fn unary(&mut self) -> Option<f64> {
        if self.eat(b'-') {
            return Some(-self.unary()?);
        }
        if self.eat(b'+') {
            return self.unary();
        }
        self.power()
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.postfix()?;
        if self.eat(b'^') {
            // Right-associative, and binds tighter than a leading minus on the right.
            let exp = self.unary()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn postfix(&mut self) -> Option<f64> {
        let mut v = self.atom()?;
        loop {
            if self.peek() == Some(b'%') && self.percent_ends() {
                self.i += 1;
                v /= 100.0;
            } else if self.eat(b'!') {
                if v < 0.0 || v > 170.0 || v.fract() != 0.0 {
                    return None;
                }
                v = (1..=v as u64).fold(1.0, |a, n| a * n as f64);
            } else {
                return Some(v);
            }
        }
    }

    fn atom(&mut self) -> Option<f64> {
        if self.eat(b'(') {
            let v = self.expr()?;
            self.eat(b')'); // A missing last bracket is forgiven, as Spotlight does.
            return Some(v);
        }
        let rest = &self.s[self.i..];
        for (name, f) in FUNCTIONS {
            if rest.starts_with(name.as_bytes()) {
                self.i += name.len();
                return Some(f(self.atom_or_unary()?));
            }
        }
        if rest.starts_with(b"pi") {
            self.i += 2;
            return Some(std::f64::consts::PI);
        }
        if rest.starts_with(b"e") && !rest.starts_with(b"exp") {
            self.i += 1;
            return Some(std::f64::consts::E);
        }
        let start = self.i;
        while matches!(self.peek(), Some(b'0'..=b'9' | b'.')) {
            self.i += 1;
        }
        std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()
    }

    fn atom_or_unary(&mut self) -> Option<f64> {
        self.power()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums() {
        assert_eq!(answer("12*7+3"), Some(87.0));
        assert_eq!(answer("2^10"), Some(1024.0));
        assert_eq!(answer("(1+2)*3"), Some(9.0));
        assert_eq!(answer("-2^2"), Some(-4.0));
        assert_eq!(answer("2pi").map(|v| (v * 1000.0).round()), Some(6283.0));
        assert_eq!(answer("sqrt(16)+1"), Some(5.0));
        assert_eq!(answer("50%*200"), Some(100.0));
        assert_eq!(answer("10 % 3"), Some(1.0));
        assert_eq!(answer("5!"), Some(120.0));
        assert_eq!(answer("1,000*3"), Some(3000.0));
        assert_eq!(answer("(2+3"), Some(5.0));
    }

    #[test]
    fn not_sums() {
        assert_eq!(answer("42"), None);
        assert_eq!(answer("code"), None);
        assert_eq!(answer("visual studio"), None);
        assert_eq!(answer("1/0"), None);
        assert_eq!(answer("-"), None);
        assert_eq!(answer("edge"), None);
    }

    #[test]
    fn reads_well() {
        assert_eq!(format(87.0), "87");
        assert_eq!(format(1234567.0), "1,234,567");
        assert_eq!(format(0.1 + 0.2), "0.3");
        assert_eq!(format(-2.5), "-2.5");
        assert_eq!(format(1.0 / 3.0), "0.3333333333");
    }
}
