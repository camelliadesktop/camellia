# camellia_calculator

The Calculator (`org.camelliadesktop.Calculator`), a libcosmic app over
[`fend-core`](https://crates.io/crates/fend-core). Design:
[documentation/calculator.md](../documentation/calculator.md).

## Percentages

| Written | Answer | Rule |
|---|---|---|
| `200+10%`, `200−10%` | 220, 180 | Added or taken away: of what stands before it, as at a till |
| `200+10%+10%` | 242 | One after another |
| `200×10%`, `100÷10%` | 20, 1000 | Otherwise `10%` is 0.1 |
| `10%²`, `4^50%` | 0.01, 2 | `%` belongs to the number, brackets or function just before it |
| `5²%`, `5^2%` | 0.25, ~1.03 | A power written with its key is part of that number; `^` is not |

These are the Calculator's rules, in `src/sums.rs`, not `fend-core`'s, which
reads `%` as a unit: there `200+10%` is 200.1 and `100/10%` is 0.1.

## The number e

The keypad's `e` is the number, 2.718…. After a digit it is written with a space,
`2 e+5` (10.44). Without one, `2e+5` is an exponent, 200000; the keyboard can
write either.

## Angles

Radians, or degrees with `°`: `sin(30°)` is 0.5.

## Limits

A sum may be 1000 characters long and 14 brackets deep, and take 300 ms (50 ms
while it is being written, for the answer so far). Past any of these the answer
is "too large", so no paste can freeze or stop the app.

## Source

- `src/sums.rs`: a sum as people write it, to the engine's language and back.
- `src/entry.rs`: the sum being written, and what each key does to it.
- `src/app.rs`: the window.

Tests: `fx test camellia_calculator_tests`, and the scenarios `calculator` and
`calculator_scientific`.
