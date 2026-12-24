// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Between what a person writes and what `fend-core` reads: the region's
//! decimal separator, the keypad's signs, everyday percentages, and a limit on
//! how long a sum may take. Pure.

use std::time::{Duration, Instant};

/// A sum still running after this is given up: `9^9^9` would never end.
const TIME_LIMIT: Duration = Duration::from_millis(300);
/// The same while the sum is being written: the window waits for it.
const PREVIEW_LIMIT: Duration = Duration::from_millis(50);
/// No sum by hand is longer; a paste can be.
const MAX_SUM: usize = 1000;
/// Brackets within brackets, as the engine is given them. It takes twice as
/// long to read a sum for each one, and no time limit stops it.
const MAX_DEPTH: usize = 14;
/// Reading a sum recurses for each sign and power too. The thread that does it
/// has room for `MAX_SUM` of them; the window's own has not.
const STACK: usize = 32 * 1024 * 1024;
/// A longer answer is no use to a reader, and slow to draw.
const MAX_ANSWER: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decimal {
    Point,
    Comma,
}

impl Decimal {
    pub fn mark(self) -> char {
        match self {
            Decimal::Point => '.',
            Decimal::Comma => ',',
        }
    }

    fn grouping(self) -> char {
        match self {
            Decimal::Point => ',',
            Decimal::Comma => '.',
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// In the region's style, ready to go into the next sum.
    pub text: String,
    /// Rounded: the answer has more digits than it shows.
    pub approximate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Not a sum, or not a finished one.
    Unreadable,
    DivisionByZero,
    /// It would take too long, or the answer is too long to show.
    TooLarge,
}

/// The answer to `sum`; `None` for nothing but spaces.
pub fn work_out(sum: &str, decimal: Decimal) -> Option<Result<Answer, Problem>> {
    within(TIME_LIMIT, sum, decimal)
}

/// The answer to a sum still being written, if there is one yet.
pub fn preview(sum: &str, decimal: Decimal) -> Option<Answer> {
    within(PREVIEW_LIMIT, sum, decimal)?.ok()
}

fn within(limit: Duration, sum: &str, decimal: Decimal) -> Option<Result<Answer, Problem>> {
    if sum.trim().is_empty() {
        return None;
    }
    if sum.len() > MAX_SUM {
        return Some(Err(Problem::TooLarge));
    }
    let answer = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("sum".into())
            .stack_size(STACK)
            .spawn_scoped(scope, || {
                // Before anything recurses, and again with what was added.
                if depth(sum) > MAX_DEPTH {
                    return Err(Problem::TooLarge);
                }
                let sum = for_engine(sum, decimal);
                if depth(&sum) > MAX_DEPTH {
                    return Err(Problem::TooLarge);
                }
                evaluate(&sum, limit)
            })
            .ok()?
            .join()
            .ok()
    });
    Some(answer.unwrap_or(Err(Problem::Unreadable)).map(|(text, approximate)| Answer {
        text: text.replace('.', &decimal.mark().to_string()),
        approximate,
    }))
}

/// How many brackets and roots are open at once, at most.
fn depth(sum: &str) -> usize {
    let (mut open, mut roots, mut most) = (0usize, 0, 0);
    for c in sum.chars() {
        match c {
            '(' => open += 1,
            ')' => open = open.saturating_sub(1),
            '√' => roots += 1,
            _ => {}
        }
        // A root's own end is not looked for: `√` of a `√` is what nests.
        if c != '√' && c != '(' && !c.is_whitespace() {
            roots = 0;
        }
        most = most.max(open + roots);
    }
    most
}

/// When to give up.
struct Limit(Instant);

impl fend_core::Interrupt for Limit {
    fn should_interrupt(&self) -> bool {
        Instant::now() > self.0
    }
}

fn evaluate(sum: &str, limit: Duration) -> Result<(String, bool), Problem> {
    let limit = Limit(Instant::now() + limit);
    let mut context = fend_core::Context::new();
    match fend_core::evaluate_with_interrupt(sum, &mut context, &limit) {
        Ok(result) => {
            let text = result.get_main_result();
            let (text, approximate) = match text.strip_prefix("approx. ") {
                Some(rest) => (rest, true),
                None => (text, false),
            };
            match text.len() {
                0 => Err(Problem::Unreadable),
                n if n > MAX_ANSWER => Err(Problem::TooLarge),
                _ => Ok((text.to_string(), approximate)),
            }
        }
        Err(e) if e.contains("division by zero") => Err(Problem::DivisionByZero),
        Err(e) if e.contains("interrupted") => Err(Problem::TooLarge),
        Err(_) => Err(Problem::Unreadable),
    }
}

fn for_engine(sum: &str, decimal: Decimal) -> String {
    // The powers last: `5²%` is of 25, `5^2%` is to the power of 0.02.
    percentages(&signs(&numbers(sum, decimal)))
        .replace("⁻¹", "^(-1)")
        .replace('²', "^2")
        .replace('³', "^3")
}

/// Every number with a point, and no grouping.
fn numbers(sum: &str, decimal: Decimal) -> String {
    let mut out = String::new();
    let mut number = String::new();
    for c in sum.chars().chain(['\0']) {
        if c.is_ascii_digit() || c == '.' || c == ',' {
            number.push(c);
            continue;
        }
        out.push_str(&plain_number(&number, decimal));
        number.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

/// The region's own mark is the decimal one. The other mark groups thousands
/// only where it could: `1.234` in Germany is one thousand two hundred, but
/// `0.5` and `2.50` are what a number pad's point key means everywhere.
fn plain_number(number: &str, decimal: Decimal) -> String {
    let (whole, fraction) = match number.split_once(decimal.mark()) {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (number, None),
    };
    let groups: Vec<&str> = whole.split(decimal.grouping()).collect();
    let grouped = !groups[0].starts_with('0')
        && (1..=3).contains(&groups[0].len())
        && groups[1..].iter().all(|g| g.len() == 3);
    let whole = if groups.len() == 1 || grouped {
        groups.concat()
    } else {
        whole.replace(decimal.grouping(), ".")
    };
    match fraction {
        // A second mark is left in, for the engine to refuse.
        Some(fraction) => format!("{whole}.{}", fraction.replace(decimal.mark(), ".")),
        None => whole,
    }
}

/// The keypad's signs, and typographic ones a paste may bring.
fn signs(sum: &str) -> String {
    let mut out = String::new();
    let mut rest = sum;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match c {
            '×' | '·' | '∙' => out.push('*'),
            '÷' | '∶' => out.push('/'),
            '−' | '–' => out.push('-'),
            '\u{a0}' | '\u{202f}' => out.push(' '),
            '√' => {
                // Of the number or the brackets that follow: √9+1 is 4.
                let operand = operand(rest.trim_start());
                rest = &rest.trim_start()[operand.len()..];
                let of = signs(operand);
                out.push_str(&match of.starts_with('(') && closing(&of) == Some(of.len()) {
                    true => format!("(sqrt{of})"),
                    false => format!("(sqrt({of}))"),
                });
            }
            _ => out.push(c),
        }
    }
    out
}

/// The first operand of `text`: brackets, another root, a number or a name.
fn operand(text: &str) -> &str {
    match text.chars().next() {
        Some('(') => &text[..closing(text).unwrap_or(text.len())],
        Some('√') => {
            let inner = text['√'.len_utf8()..].trim_start();
            &text[..text.len() - inner.len() + operand(inner).len()]
        }
        _ => {
            let end = text.find(|c: char| !(c.is_alphanumeric() || c == '.')).unwrap_or(text.len());
            &text[..end]
        }
    }
}

/// Just past the bracket that closes the one `text` starts with.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// `200+10%` as a till has it, 220: a percentage added or taken away is of what
/// stands before it. Any other `10%` is 0.1, the number it follows and no more:
/// `100÷10%` is 1000.
fn percentages(sum: &str) -> String {
    if !sum.contains('%') {
        return sum.to_string();
    }
    let mut done = String::new();
    // Whether the last thing done was to add or take a percentage.
    let mut scaled = false;
    // The term being read, and the sign before it.
    let mut term = String::new();
    let mut sign = None;
    let mut rest = sum;
    while let Some(c) = rest.chars().next() {
        if c == '(' {
            let end = closing(rest).unwrap_or(rest.len());
            let inner = rest[1..end].strip_suffix(')').unwrap_or_else(|| &rest[1..end]);
            let close = if rest[..end].ends_with(')') { ")" } else { "" };
            term.push_str(&format!("({}{close}", percentages(inner)));
            rest = &rest[end..];
            continue;
        }
        // A sign after an operator belongs to its number: 2*-3, 2^-1.
        let binary = matches!(c, '+' | '-')
            && term.trim_end().ends_with(|c: char| !"*/^".contains(c))
            && !(ends_in_exponent(&term) && rest[1..].starts_with(|c: char| c.is_ascii_digit()));
        if binary {
            scaled = add_term(&mut done, scaled, sign, &term);
            term.clear();
            sign = Some(c);
        } else {
            term.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    add_term(&mut done, scaled, sign, &term);
    done
}

/// Whether the term was a percentage of what was `done`.
fn add_term(done: &mut String, scaled: bool, sign: Option<char>, term: &str) -> bool {
    let percent = term
        .trim()
        .strip_suffix('%')
        .filter(|n| !n.trim().is_empty() && !n.contains(['%', '*', '/', '^']));
    match (sign, percent) {
        (Some(sign), Some(n)) => {
            // One percentage after another needs no brackets around the last.
            if !scaled {
                *done = format!("({done})");
            }
            done.push_str(&format!("*(1{sign}({n})/100)"));
            true
        }
        _ => {
            if let Some(sign) = sign {
                done.push(sign);
            }
            done.push_str(&hundredths(term));
            false
        }
    }
}

/// Each `%` as a hundredth of the number, brackets or function it follows.
fn hundredths(term: &str) -> String {
    let mut out = String::new();
    for c in term.chars() {
        if c == '%' {
            let of = out.split_off(last_operand(&out));
            // Of nothing, for the engine to refuse: to it `()` is 1.
            out.push_str(&match of.trim().is_empty() {
                true => "*(1/100)".to_string(),
                false => format!("({of}/100)"),
            });
        } else {
            out.push(c);
        }
    }
    out
}

/// Where the last operand of `text` starts, with what is written after it: the
/// `5!` of `2*5!`, the `sin(30°)` of `2*sin(30°)`.
fn last_operand(text: &str) -> usize {
    let name_or_number =
        |text: &str| text.trim_end_matches(|c: char| c.is_alphanumeric() || c == '.').len();
    let bare = text.trim_end_matches(|c: char| c.is_whitespace() || "!°²³⁻¹".contains(c));
    if bare.ends_with(')') {
        let mut depth = 0;
        for (i, c) in bare.char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return name_or_number(&bare[..i]);
            }
        }
        return 0;
    }
    let start = name_or_number(bare);
    match bare[..start].strip_suffix(['+', '-']) {
        Some(before) if ends_in_exponent(before) => name_or_number(before),
        _ => start,
    }
}

/// Whether `text` ends as the `1e` of `1e-5`, or the `1E` of `1E-5`, does.
fn ends_in_exponent(text: &str) -> bool {
    text.strip_suffix(['e', 'E'])
        .is_some_and(|n| n.ends_with(|c: char| c.is_ascii_digit() || c == '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(sum: &str) -> String {
        answer(sum, Decimal::Point)
    }

    fn comma(sum: &str) -> String {
        answer(sum, Decimal::Comma)
    }

    fn answer(sum: &str, decimal: Decimal) -> String {
        match work_out(sum, decimal) {
            None => "nothing".into(),
            Some(Err(problem)) => format!("{problem:?}"),
            Some(Ok(a)) => format!("{}{}", if a.approximate { "~" } else { "" }, a.text),
        }
    }

    #[test]
    fn everyday_sums() {
        for (sum, want) in [
            ("1+2×3", "7"),
            ("(1+2)×3", "9"),
            ("0.1+0.2", "0.3"),
            ("7−10", "-3"),
            ("6÷4", "1.5"),
            ("2×-3", "-6"),
            ("1÷3", "~0.3333333333"),
            ("5!", "120"),
            ("2^10", "1024"),
            ("5²+2³", "33"),
            // The keypad's e, and the keyboard's exponent.
            ("2 e+5", "~10.4365636569"),
            ("2e+5", "200000"),
            ("  ", "nothing"),
        ] {
            assert_eq!(point(sum), want, "{sum}");
        }
    }

    #[test]
    fn percentages_are_a_tills() {
        for (sum, want) in [
            ("200+10%", "220"),
            ("200-10%", "180"),
            ("200+50+10%", "275"),
            ("200+10%+10%", "242"),
            ("200×10%", "20"),
            ("10%", "0.1"),
            ("10%+5", "5.1"),
            ("2×(100+10%)", "220"),
            ("(100+100)+10%", "220"),
            ("200+10%×50", "205"),
            ("200+2.5%", "205"),
            ("-50+10%", "-55"),
        ] {
            assert_eq!(point(sum), want, "{sum}");
        }
    }

    #[test]
    fn a_percentage_is_of_the_number_before_it_alone() {
        for (sum, want) in [
            ("100÷10%", "1000"),
            ("100÷10%÷10%", "10000"),
            ("10%²", "0.01"),
            ("10%⁻¹", "10"),
            ("10%×10%", "0.01"),
            ("50%%", "0.005"),
            ("5²%", "0.25"),
            ("100÷(5+5)%", "1000"),
            ("100÷√25%", "2000"),
            ("100÷5!%", "~83.3333333333"),
            ("1÷sin(30°)%", "200"),
            ("4^50%", "2"),
            ("4^-50%", "0.5"),
            ("200+10²%", "400"),
            ("1e+2%", "1"),
            ("1÷1e-2%", "10000"),
            ("1÷1E-2%", "10000"),
        ] {
            assert_eq!(point(sum), want, "{sum}");
        }
    }

    #[test]
    fn roots_and_inverses() {
        for (sum, want) in [
            ("√9", "3"),
            ("√9+1", "4"),
            ("√(9+16)", "5"),
            ("2√9", "6"),
            ("√√16", "2"),
            ("√ 9", "3"),
            ("4⁻¹", "0.25"),
            ("√2", "~1.4142135624"),
            ("√(√(81)+7)", "4"),
        ] {
            assert_eq!(point(sum), want, "{sum}");
        }
    }

    #[test]
    fn a_decimal_comma_region() {
        for (sum, want) in [
            ("0,1+0,2", "0,3"),
            ("1.234,5+1", "1235,5"),
            ("1.234×2", "2468"),
            ("1.234.567", "1234567"),
            // The number pad's point, where it cannot be grouping.
            ("0.5+1", "1,5"),
            ("2.50×2", "5"),
            ("1234.567×1", "1234,567"),
            ("0.500×2", "1"),
            ("200+2,5%", "205"),
            ("1÷3", "~0,3333333333"),
            ("1,2,3", "Unreadable"),
        ] {
            assert_eq!(comma(sum), want, "{sum}");
        }
    }

    #[test]
    fn a_decimal_point_region() {
        for (sum, want) in
            [("1,234.5+1", "1235.5"), ("1,234,567", "1234567"), ("0,5+1", "1.5"), (".5+.5", "1")]
        {
            assert_eq!(point(sum), want, "{sum}");
        }
    }

    /// An answer goes into the next sum as it is written.
    #[test]
    fn an_answer_reads_back_as_itself() {
        for decimal in [Decimal::Point, Decimal::Comma] {
            for sum in ["1÷8", "1000000+0", "1234÷1000", "0-5", "10^30"] {
                let first = work_out(sum, decimal).unwrap().unwrap().text;
                let again = work_out(&first, decimal).unwrap().unwrap().text;
                assert_eq!(first, again, "{sum} {decimal:?}");
            }
        }
    }

    #[test]
    fn what_has_no_answer_says_so_and_soon() {
        assert_eq!(point("1÷0"), "DivisionByZero");
        for sum in ["5+", "(", "2+*3", "hello there", "%", "5+%", "√"] {
            assert_eq!(point(sum), "Unreadable", "{sum}");
        }
        let start = Instant::now();
        for sum in ["9^999999", "9^9^9^9", "99999!"] {
            assert_eq!(point(sum), "TooLarge", "{sum}");
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    }

    #[test]
    fn a_preview_gives_up_sooner() {
        assert_eq!(preview("1+", Decimal::Point), None);
        assert_eq!(preview("1+2", Decimal::Point).unwrap().text, "3");
        assert_eq!(preview("9^9^9^9", Decimal::Point), None);
    }

    /// The deepest sums `MAX_SUM` allows are read without running out of stack.
    #[test]
    fn a_hostile_paste_is_survived() {
        assert_eq!(point(&"9".repeat(MAX_SUM + 1)), "TooLarge");
        for piece in ["(", "√", "√(", "-", "2^", "%", "(1%+", "sin(", "!", "1/", "²", "e+", ")"]
        {
            for end in ["", "1", "1%", "%"] {
                let sum = piece.repeat((MAX_SUM - end.len()) / piece.len()) + end;
                let _ = work_out(&sum, Decimal::Point);
            }
        }
        let nested = |depth| format!("{}1{}", "(1+".repeat(depth), ")".repeat(depth));
        assert_eq!(point(&nested(12)), "13");
        assert_eq!(point(&nested(100)), "TooLarge");
        // Long is not deep.
        assert_eq!(point(&format!("1{}", "+100%".repeat(20))), "1048576");
        assert_eq!(point(&format!("0{}", "+(1)".repeat(200))), "200");
    }
}
