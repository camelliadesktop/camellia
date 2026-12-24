// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The sum being written, and what each key does to it. Pure.

/// What the keypad writes that is longer than a character, longest first: one
/// press of the backspace takes one back.
const WORDS: [&str; 14] = [
    "asin(", "acos(", "atan(", " mod ", "sin(", "cos(", "tan(", "log(", "10^(", "ln(", "⁻¹", "√(",
    "^(", " e",
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub text: String,
    /// The text is the last sum's answer: a number typed now starts a new sum,
    /// an operator goes on from it.
    pub is_answer: bool,
}

impl Entry {
    /// A key of the keypad.
    pub fn write(&mut self, key: &str) {
        if self.is_answer && starts_a_number(key) {
            self.text.clear();
        }
        self.text.push_str(key);
        self.is_answer = false;
    }

    /// The keypad's `e`, the number. After a digit it stands apart: `2e+5` is
    /// two hundred thousand.
    pub fn write_e(&mut self) {
        let after_a_digit = self.text.ends_with(|c: char| c.is_ascii_digit());
        self.write(if after_a_digit && !self.is_answer { " e" } else { "e" });
    }

    /// The text as the keyboard left it.
    pub fn edit(&mut self, text: String) {
        let added = text.strip_prefix(&self.text).filter(|a| !a.is_empty()).map(str::to_string);
        match added {
            Some(added) => self.write(&added),
            None => {
                self.text = text;
                self.is_answer = false;
            }
        }
    }

    pub fn back(&mut self) {
        match WORDS.iter().find(|w| self.text.ends_with(**w)) {
            Some(word) => self.text.truncate(self.text.len() - word.len()),
            None => {
                self.text.pop();
            }
        }
        self.is_answer = false;
    }

    pub fn answer(&mut self, text: String) {
        self.text = text;
        self.is_answer = true;
    }
}

/// Whether `key` begins a number, rather than doing something to the one
/// before it.
fn starts_a_number(key: &str) -> bool {
    key.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '.' | ',' | '(' | '√' | '∛'))
        && !key.starts_with(['²', '³'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after_an_answer() -> Entry {
        let mut entry = Entry::default();
        entry.answer("220".into());
        entry
    }

    #[test]
    fn an_operator_goes_on_from_the_answer_and_a_number_starts_again() {
        for (key, want) in
            [("+", "220+"), ("²", "220²"), ("⁻¹", "220⁻¹"), ("%", "220%"), (" mod ", "220 mod ")]
        {
            let mut entry = after_an_answer();
            entry.write(key);
            assert_eq!(entry.text, want);
        }
        for key in ["7", ",", "√(", "sin(", "π", "("] {
            let mut entry = after_an_answer();
            entry.write(key);
            assert_eq!(entry.text, key);
        }
    }

    #[test]
    fn the_keyboard_does_as_the_keypad() {
        let mut entry = after_an_answer();
        entry.edit("2205".into());
        assert_eq!(entry.text, "5");
        entry.edit("52".into());
        assert_eq!(entry.text, "52");
        let mut entry = after_an_answer();
        entry.edit("220*".into());
        assert_eq!(entry.text, "220*");
        let mut entry = after_an_answer();
        entry.edit("22".into());
        assert_eq!(entry, Entry { text: "22".into(), is_answer: false });
    }

    #[test]
    fn e_is_a_number_not_an_exponent() {
        let mut entry = Entry::default();
        entry.write_e();
        assert_eq!(entry.text, "e");
        entry.write("+2");
        entry.write_e();
        assert_eq!(entry.text, "e+2 e");
        entry.back();
        assert_eq!(entry.text, "e+2");
        let mut entry = after_an_answer();
        entry.write_e();
        assert_eq!(entry.text, "e", "a number starts a new sum");
    }

    #[test]
    fn backspace_takes_back_one_key() {
        let mut entry = Entry::default();
        for key in ["2", "×", "asin(", "5", " mod ", "⁻¹"] {
            entry.write(key);
        }
        for want in ["2×asin(5 mod ", "2×asin(5", "2×asin(", "2×", "2", "", ""] {
            entry.back();
            assert_eq!(entry.text, want);
        }
    }
}
