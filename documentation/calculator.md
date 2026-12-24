# Calculator

Status: complete.

Camellia's own calculator (`camellia_calculator`), started from the application
template (T-APP) and its first real use. `cosmic-ext-calculator` (GPL-3.0, a
keypad around the Linux program `qalc`) is a behavioural reference; none of its
code is used.

## 1. Parts

| File | What it does |
|---|---|
| `src/sums.rs` | A sum as people write it, to `fend-core`'s language and back. Pure |
| `src/entry.rs` | The sum being written, and what each key does to it. Pure |
| `src/app.rs` | The window |

The arithmetic is [`fend-core`](https://crates.io/crates/fend-core) (Rust, MIT,
no dependencies): exact decimals and fractions, large integers, functions,
units. Its currency rates are off, so the app has no network permission.

## 2. What `sums.rs` adds

- **`%` as a till has it**: added to or taken from what stands before it, so
  `200+10%` is 220. Anywhere else it is a hundredth of the number before it and
  no more: `200×10%` is 20, `100÷10%` is 1000, `10%²` is 0.01. The engine's own
  `%` is a unit, which would make these 200.1, 2000%, 10% and 0.1%.
- `√`, `⁻¹`, `²`, `³`, `×`, `÷` and `−`, which the keypad writes.
- **The region's decimal mark**, a point or a comma, in and out. It comes from
  `camellia_l10n::format`, as every number in Camellia does, when the app
  starts. Answers have no thousands separator, so they can be used again as
  they are; one that is typed or pasted is accepted.
- `≈` before a rounded answer, `=` before an exact one.
- An unfinished sum, a division by zero and a number too large each have their
  own message.
- **Limits**, for a paste: 1000 characters, 14 brackets deep (the engine takes
  twice as long to read a sum for each, and checks no time limit meanwhile),
  300 ms, or 50 ms while the sum is still being written. It is worked out on a
  thread of its own with a stack that holds the longest.

Angles are in radians unless written with `°`, which has a key: `sin(30°)` is
0.5. There is no degrees mode to forget. The `e` key writes a space after a digit:
`2e+5` is 200000, `2 e+5` is 10.44.

## 3. The window

The history, the entry, the answer so far, and the keys. The entry is a text
field that keeps the keyboard, so typing, selecting, copying and pasting need
nothing of their own; the keypad writes at its end. `Enter` or `=` works the sum
out and puts it in the history, `Escape` clears.

After `=` the entry holds the answer: an operator goes on from it, a number
starts a new sum. Clicking a sum in the history writes its answer. The history
is kept while the app runs, 100 sums long.

View > Scientific keys is kept in the app's cosmic-config.

## 4. Acceptance

- Unit tests: the sums in both decimal styles; the entry's keys.
- T3 `calculator`: a sum by keypad, another by keyboard that goes on from it,
  a result used again from the history. `calculator_scientific`: the keys, and
  a sum with a sine in degrees.
