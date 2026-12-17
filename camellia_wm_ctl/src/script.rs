// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! T1: the `wm-ctl input` script language, and its lowering to device
//! reports. Pure, so every rule below is pinned by a unit test rather than by
//! a FEMU run.
//!
//! A script is steps separated by `;` or newlines (grammar in
//! `documentation/t0_t1_scripted_input.md` §2.1). Each step lowers to
//! [`Action`]s, and each action is exactly one FIDL call on
//! `fuchsia.ui.test.input.{Keyboard,Mouse}`.

use fidl_fuchsia_input::Key;

/// The largest relative movement one mouse report may carry
/// (`fuchsia.ui.test.input/mouse.fidl`: `movement_*` in [-1000, 1000]).
pub const MAX_MOVE: i64 = 1000;

/// Reports of `(-MAX_MOVE, -MAX_MOVE)` that pin the cursor at `(0, 0)`.
/// scene_manager clamps the cursor to `[0, display]`, so this only has to
/// exceed the widest display we target: 8 covers 8K.
pub const HOME_REPORTS: usize = 8;

const DEFAULT_DRAG_STEPS: u32 = 12;
const DEFAULT_DRAG_STEP_MS: u64 = 16;
/// S6d: a paced drag waits this long after its press, so the client sees the
/// press -- a frame of it -- before the pointer moves (T1 section 7.3: a
/// press on a client must be followed by a frame). Found on FEMU (~11 Hz): a
/// drag whose first move came 40 ms after its press started in the app only
/// sometimes.
const PRESS_SETTLE_MS: u64 = 150;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Key(Key),
    Down(Key),
    Up(Key),
    Chord(Vec<Key>),
    Type(String),
    Home,
    Move {
        x: i64,
        y: i64,
    },
    RMove {
        dx: i64,
        dy: i64,
    },
    Press(Button),
    Release(Button),
    Click {
        button: Button,
        at: Option<(i64, i64)>,
    },
    DoubleClick {
        at: Option<(i64, i64)>,
    },
    Drag {
        from: (i64, i64),
        to: (i64, i64),
        steps: u32,
        step_ms: u64,
    },
    Scroll {
        v: i64,
        h: i64,
    },
    Wait(u64),
    /// F5: a media button pressed and released (volume keys).
    Media(MediaButton),
}

/// F5: the media buttons a script can press -- what a keyboard's volume keys
/// arrive as (`fuchsia.ui.policy` media buttons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaButton {
    VolumeUp,
    VolumeDown,
}

/// One FIDL call.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// `Keyboard.SimulateKeyEvent`: the full set of keys now down.
    Keys(Vec<Key>),
    /// `Keyboard.SimulateUsAsciiTextEntry`.
    Text(String),
    /// `Mouse.SimulateMouseEvent`: the full set of buttons now down, plus a
    /// relative movement and wheel detents.
    Mouse {
        buttons: Vec<Button>,
        dx: i64,
        dy: i64,
        scroll_v: i64,
        scroll_h: i64,
    },
    Wait(u64),
    /// F5: `MediaButtonsDevice.SimulateButtonPress`.
    Media(MediaButton),
}

/// A key name, case-insensitive. A superset of `camellia_wm`'s
/// `keyboard::parse_key` (the WM's binding names all parse here too), plus
/// the modifier aliases and `Mod`, which resolves to `mod_key`.
pub fn parse_key(s: &str, mod_key: Key) -> Option<Key> {
    let upper = s.to_uppercase();
    let key = match upper.as_str() {
        "MOD" => mod_key,
        "SHIFT" | "LEFTSHIFT" | "LSHIFT" => Key::LeftShift,
        "RIGHTSHIFT" | "RSHIFT" => Key::RightShift,
        "CTRL" | "CONTROL" | "LEFTCTRL" | "LCTRL" => Key::LeftCtrl,
        "RIGHTCTRL" | "RCTRL" => Key::RightCtrl,
        "ALT" | "LEFTALT" | "LALT" => Key::LeftAlt,
        "RIGHTALT" | "RALT" | "ALTGR" => Key::RightAlt,
        "META" | "SUPER" | "LEFTMETA" | "LMETA" | "LEFTSUPER" | "LSUPER" => Key::LeftMeta,
        "RIGHTMETA" | "RMETA" | "RIGHTSUPER" | "RSUPER" => Key::RightMeta,
        "ENTER" | "RETURN" => Key::Enter,
        "SPACE" => Key::Space,
        "TAB" => Key::Tab,
        "ESCAPE" | "ESC" => Key::Escape,
        "BACKSPACE" => Key::Backspace,
        "DELETE" | "DEL" => Key::Delete,
        "INSERT" => Key::Insert,
        "HOME" => Key::Home,
        "END" => Key::End,
        "PAGEUP" | "PGUP" => Key::PageUp,
        "PAGEDOWN" | "PGDN" => Key::PageDown,
        "LEFT" => Key::Left,
        "RIGHT" => Key::Right,
        "UP" => Key::Up,
        "DOWN" => Key::Down,
        "CAPSLOCK" | "CAPS" => Key::CapsLock,
        "GRAVE" | "GRAVEACCENT" | "BACKTICK" | "`" => Key::GraveAccent,
        "MINUS" | "-" => Key::Minus,
        "EQUALS" | "EQUAL" | "=" => Key::Equals,
        "LEFTBRACE" | "LEFTBRACKET" | "[" => Key::LeftBrace,
        "RIGHTBRACE" | "RIGHTBRACKET" | "]" => Key::RightBrace,
        "BACKSLASH" | "\\" => Key::Backslash,
        "SEMICOLON" => Key::Semicolon,
        "APOSTROPHE" | "QUOTE" | "'" => Key::Apostrophe,
        "COMMA" | "," => Key::Comma,
        "DOT" | "PERIOD" | "." => Key::Dot,
        "SLASH" | "/" => Key::Slash,
        "F1" => Key::F1,
        "F2" => Key::F2,
        "F3" => Key::F3,
        "F4" => Key::F4,
        "F5" => Key::F5,
        "F6" => Key::F6,
        "F7" => Key::F7,
        "F8" => Key::F8,
        "F9" => Key::F9,
        "F10" => Key::F10,
        "F11" => Key::F11,
        "F12" => Key::F12,
        // F3b: the power key, the power button's stand-in on x64.
        "POWER" => Key::Power,
        "0" => Key::Key0,
        "1" => Key::Key1,
        "2" => Key::Key2,
        "3" => Key::Key3,
        "4" => Key::Key4,
        "5" => Key::Key5,
        "6" => Key::Key6,
        "7" => Key::Key7,
        "8" => Key::Key8,
        "9" => Key::Key9,
        s if s.len() == 1 && s.as_bytes()[0].is_ascii_uppercase() => letter(s.as_bytes()[0])?,
        _ => return None,
    };
    Some(key)
}

fn letter(b: u8) -> Option<Key> {
    const LETTERS: [Key; 26] = [
        Key::A,
        Key::B,
        Key::C,
        Key::D,
        Key::E,
        Key::F,
        Key::G,
        Key::H,
        Key::I,
        Key::J,
        Key::K,
        Key::L,
        Key::M,
        Key::N,
        Key::O,
        Key::P,
        Key::Q,
        Key::R,
        Key::S,
        Key::T,
        Key::U,
        Key::V,
        Key::W,
        Key::X,
        Key::Y,
        Key::Z,
    ];
    LETTERS.get(b.checked_sub(b'A')? as usize).copied()
}

fn parse_button(s: &str) -> Option<Button> {
    match s.to_lowercase().as_str() {
        "left" | "l" | "1" => Some(Button::Left),
        "right" | "r" | "2" => Some(Button::Right),
        "middle" | "m" | "3" => Some(Button::Middle),
        _ => None,
    }
}

/// Parse a whole script. Errors name the 1-based step and the step's text.
pub fn parse(script: &str, mod_key: Key) -> Result<Vec<Step>, String> {
    script
        .split(|c| c == ';' || c == '\n')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .enumerate()
        .map(|(i, text)| {
            parse_step(text, mod_key).map_err(|e| format!("step {} `{text}`: {e}", i + 1))
        })
        .collect()
}

fn parse_step(text: &str, mod_key: Key) -> Result<Step, String> {
    let (verb, rest) = match text.split_once(char::is_whitespace) {
        Some((v, r)) => (v, r.trim()),
        None => (text, ""),
    };
    let args: Vec<&str> = rest.split_whitespace().collect();
    let key = |s: &str| parse_key(s, mod_key).ok_or_else(|| format!("unknown key `{s}`"));
    let int = |s: &str| s.parse::<i64>().map_err(|_| format!("not an integer: `{s}`"));
    let point = |a: &[&str]| -> Result<(i64, i64), String> {
        let (x, y) = (int(a[0])?, int(a[1])?);
        if x < 0 || y < 0 {
            return Err("coordinates are physical pixels and cannot be negative".into());
        }
        Ok((x, y))
    };
    let one_key = || match args.as_slice() {
        [k] => key(k),
        _ => Err("takes exactly one key".to_string()),
    };

    match verb.to_lowercase().as_str() {
        "key" => Ok(Step::Key(one_key()?)),
        "down" => Ok(Step::Down(one_key()?)),
        "up" => Ok(Step::Up(one_key()?)),
        "chord" => match args.as_slice() {
            [combo] => {
                let keys = combo.split('+').map(key).collect::<Result<Vec<_>, _>>()?;
                Ok(Step::Chord(keys))
            }
            _ => Err("takes one `A+B+K` combination".into()),
        },
        "type" => {
            let t = rest
                .strip_prefix('"')
                .and_then(|r| r.strip_suffix('"'))
                .or_else(|| rest.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')))
                .unwrap_or(rest);
            if t.is_empty() {
                return Err("nothing to type".into());
            }
            if !t.is_ascii() {
                return Err("SimulateUsAsciiTextEntry types US ASCII only".into());
            }
            Ok(Step::Type(t.to_string()))
        }
        "home" if args.is_empty() => Ok(Step::Home),
        "move" if args.len() == 2 => {
            let (x, y) = point(&args)?;
            Ok(Step::Move { x, y })
        }
        "rmove" if args.len() == 2 => Ok(Step::RMove { dx: int(args[0])?, dy: int(args[1])? }),
        "press" | "release" => {
            let button = match args.as_slice() {
                [] => Button::Left,
                [b] => parse_button(b).ok_or_else(|| format!("unknown button `{b}`"))?,
                _ => return Err("takes at most one button".into()),
            };
            Ok(if verb.eq_ignore_ascii_case("press") {
                Step::Press(button)
            } else {
                Step::Release(button)
            })
        }
        "click" => {
            let (button, coords) = match args.first().and_then(|b| parse_button(b)) {
                // `1`..`3` are also buttons, so a bare `click 1 2` would be
                // ambiguous: a lone leading number is a coordinate only when
                // two numbers follow nothing else.
                Some(b) if args.len() != 2 => (b, &args[1..]),
                _ => (Button::Left, &args[..]),
            };
            let at = match coords {
                [] => None,
                [_, _] => Some(point(coords)?),
                _ => return Err("usage: click [button] [x y]".into()),
            };
            Ok(Step::Click { button, at })
        }
        "dclick" => match args.as_slice() {
            [] => Ok(Step::DoubleClick { at: None }),
            [_, _] => Ok(Step::DoubleClick { at: Some(point(&args)?) }),
            _ => Err("usage: dclick [x y]".into()),
        },
        "drag" if (4..=6).contains(&args.len()) => {
            let from = point(&args[0..2])?;
            let to = point(&args[2..4])?;
            let steps = match args.get(4) {
                Some(s) => s.parse::<u32>().map_err(|_| format!("bad step count `{s}`"))?,
                None => DEFAULT_DRAG_STEPS,
            };
            if steps == 0 {
                return Err("a drag needs at least one step".into());
            }
            let step_ms = match args.get(5) {
                Some(s) => s.parse::<u64>().map_err(|_| format!("bad step delay `{s}`"))?,
                None => DEFAULT_DRAG_STEP_MS,
            };
            Ok(Step::Drag { from, to, steps, step_ms })
        }
        "scroll" if (1..=2).contains(&args.len()) => Ok(Step::Scroll {
            v: int(args[0])?,
            h: args.get(1).map(|s| int(s)).transpose()?.unwrap_or(0),
        }),
        "media" => match args.as_slice() {
            [b] => match b.to_lowercase().as_str() {
                "volume_up" | "volumeup" => Ok(Step::Media(MediaButton::VolumeUp)),
                "volume_down" | "volumedown" => Ok(Step::Media(MediaButton::VolumeDown)),
                _ => Err(format!("unknown media button `{b}` (volume_up, volume_down)")),
            },
            _ => Err("usage: media volume_up|volume_down".into()),
        },
        "wait" if args.len() == 1 => {
            Ok(Step::Wait(args[0].parse().map_err(|_| format!("bad milliseconds `{}`", args[0]))?))
        }
        "home" | "move" | "rmove" | "drag" | "scroll" | "wait" => {
            Err("wrong number of arguments".into())
        }
        _ => Err(format!("unknown step `{verb}`")),
    }
}

/// Lowers steps to actions, tracking what is held and where the cursor is.
#[derive(Debug, Default)]
pub struct Lowerer {
    /// Keys down, in press order.
    keys: Vec<Key>,
    /// Buttons down, sorted (the FIDL forbids duplicates; order is ours).
    buttons: Vec<Button>,
    /// Known cursor position; `None` until this run has homed. The cursor is
    /// global in scene_manager and outlives our devices, so a run must not
    /// assume where the previous one left it.
    pos: Option<(i64, i64)>,
    out: Vec<Action>,
}

impl Lowerer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn step(&mut self, step: &Step) {
        match step {
            Step::Key(k) => {
                self.key_down(*k);
                self.key_up(*k);
            }
            Step::Down(k) => self.key_down(*k),
            Step::Up(k) => self.key_up(*k),
            Step::Chord(keys) => {
                // Only the keys this chord pressed are its to release, so a
                // chord under a held `down Mod` leaves Mod down.
                let pressed: Vec<Key> =
                    keys.iter().copied().filter(|k| !self.keys.contains(k)).collect();
                for k in &pressed {
                    self.key_down(*k);
                }
                for k in pressed.iter().rev() {
                    self.key_up(*k);
                }
            }
            Step::Type(t) => self.out.push(Action::Text(t.clone())),
            Step::Home => self.home(),
            Step::Move { x, y } => self.move_to(*x, *y),
            Step::RMove { dx, dy } => self.move_by(*dx, *dy),
            Step::Press(b) => self.button(*b, true),
            Step::Release(b) => self.button(*b, false),
            Step::Click { button, at } => {
                if let Some((x, y)) = at {
                    self.move_to(*x, *y);
                }
                self.button(*button, true);
                self.button(*button, false);
            }
            Step::DoubleClick { at } => {
                if let Some((x, y)) = at {
                    self.move_to(*x, *y);
                }
                for _ in 0..2 {
                    self.button(Button::Left, true);
                    self.button(Button::Left, false);
                }
            }
            Step::Drag { from, to, steps, step_ms } => {
                self.move_to(from.0, from.1);
                self.button(Button::Left, true);
                if *step_ms > 0 {
                    self.out.push(Action::Wait(PRESS_SETTLE_MS));
                }
                let n = i64::from(*steps);
                for i in 1..=n {
                    // Interpolate absolute targets, so rounding never
                    // accumulates and the last step lands exactly on `to`.
                    let x = from.0 + (to.0 - from.0) * i / n;
                    let y = from.1 + (to.1 - from.1) * i / n;
                    if *step_ms > 0 {
                        self.out.push(Action::Wait(*step_ms));
                    }
                    self.move_to(x, y);
                }
                self.button(Button::Left, false);
            }
            Step::Scroll { v, h } => self.out.push(Action::Mouse {
                buttons: self.buttons.clone(),
                dx: 0,
                dy: 0,
                scroll_v: *v,
                scroll_h: *h,
            }),
            Step::Wait(ms) => self.out.push(Action::Wait(*ms)),
            Step::Media(button) => self.out.push(Action::Media(*button)),
        }
    }

    /// Release anything still held and return the actions. A device's keys
    /// are not guaranteed to be released when its channel closes (design doc
    /// §0.7), so a run never exits holding anything.
    pub fn finish(mut self) -> Vec<Action> {
        if !self.keys.is_empty() {
            self.keys.clear();
            self.out.push(Action::Keys(Vec::new()));
        }
        if !self.buttons.is_empty() {
            self.buttons.clear();
            self.mouse(0, 0);
        }
        self.out
    }

    fn key_down(&mut self, k: Key) {
        if !self.keys.contains(&k) {
            self.keys.push(k);
            self.out.push(Action::Keys(self.keys.clone()));
        }
    }

    fn key_up(&mut self, k: Key) {
        if let Some(i) = self.keys.iter().position(|h| *h == k) {
            self.keys.remove(i);
            self.out.push(Action::Keys(self.keys.clone()));
        }
    }

    fn button(&mut self, b: Button, down: bool) {
        let held = self.buttons.contains(&b);
        if down && !held {
            self.buttons.push(b);
            self.buttons.sort();
        } else if !down && held {
            self.buttons.retain(|h| *h != b);
        } else {
            return;
        }
        self.mouse(0, 0);
    }

    fn home(&mut self) {
        for _ in 0..HOME_REPORTS {
            self.mouse(-MAX_MOVE, -MAX_MOVE);
        }
        self.pos = Some((0, 0));
    }

    fn move_to(&mut self, x: i64, y: i64) {
        let (cx, cy) = match self.pos {
            Some(p) => p,
            None => {
                self.home();
                (0, 0)
            }
        };
        self.move_by(x - cx, y - cy);
    }

    /// Split into reports of at most `MAX_MOVE` per axis. A zero move still
    /// sends nothing: the pipeline would turn it into a no-op sample.
    fn move_by(&mut self, mut dx: i64, mut dy: i64) {
        if let Some((x, y)) = self.pos.as_mut() {
            // Not clamped: the display size is unknown here, and the cursor
            // is clamped device-side (design doc §0.5).
            *x += dx;
            *y += dy;
        }
        while dx != 0 || dy != 0 {
            let sx = dx.clamp(-MAX_MOVE, MAX_MOVE);
            let sy = dy.clamp(-MAX_MOVE, MAX_MOVE);
            self.mouse(sx, sy);
            dx -= sx;
            dy -= sy;
        }
    }

    fn mouse(&mut self, dx: i64, dy: i64) {
        self.out.push(Action::Mouse {
            buttons: self.buttons.clone(),
            dx,
            dy,
            scroll_v: 0,
            scroll_h: 0,
        });
    }
}

/// T2: what the window manager should show once a run has been handled --
/// printed by `wm-ctl input` so the host can wait for exactly that rather
/// than sleep, without re-implementing this grammar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Expect {
    /// The cursor's final position, when the run homed (otherwise unknown).
    pub pointer: Option<(i64, i64)>,
    /// The canonical button mask the WM should end on (`root/input/
    /// mouse_buttons`: bit N = button N, 1 = primary; T1's canonicalisation).
    /// Always 0 after [`Lowerer::finish`], which releases everything.
    pub buttons: u64,
    /// Whether the run sent any mouse report at all.
    pub mouse: bool,
    /// Key events the run produces, as the WM counts them
    /// (`root/input/keys_processed_total`): one per key that changes state
    /// between consecutive reports.
    pub key_events: u64,
}

impl Expect {
    /// The line `wm-ctl input` prints, parsed by `testing/golden/waits.py`.
    pub fn line(&self) -> String {
        let mouse = match (self.mouse, self.pointer) {
            (false, _) => "-".to_string(),
            (true, None) => "?".to_string(),
            (true, Some((x, y))) => format!("{x},{y}"),
        };
        format!("expect mouse={mouse} buttons={:#x} keys={}", self.buttons, self.key_events)
    }
}

#[cfg(test)]
pub fn canonical_mask(buttons: &[Button]) -> u64 {
    buttons
        .iter()
        .map(|b| match b {
            Button::Left => 1u64 << 1,
            Button::Right => 1 << 2,
            Button::Middle => 1 << 3,
        })
        .fold(0, |m, b| m | b)
}

/// Key events a list of actions produces. A `Keys` report changes exactly the
/// keys that differ from the previous one; text entry is counted by
/// [`text_key_events`].
pub fn key_events(actions: &[Action]) -> u64 {
    let mut held: Vec<Key> = Vec::new();
    let mut n = 0u64;
    for a in actions {
        match a {
            Action::Keys(keys) => {
                n += keys.iter().filter(|k| !held.contains(k)).count() as u64;
                n += held.iter().filter(|k| !keys.contains(k)).count() as u64;
                held = keys.clone();
            }
            Action::Text(t) => n += text_key_events(t),
            _ => {}
        }
    }
    n
}

/// The physical key a US-ASCII character is typed on, and whether it needs
/// Shift -- the US QWERTY layout `input-helper` types with. The key is named
/// by its unshifted character, which is all the counting below needs.
fn us_stroke(c: char) -> Option<(char, bool)> {
    const SHIFTED: &[(char, char)] = &[
        ('~', '`'),
        ('!', '1'),
        ('@', '2'),
        ('#', '3'),
        ('$', '4'),
        ('%', '5'),
        ('^', '6'),
        ('&', '7'),
        ('*', '8'),
        ('(', '9'),
        (')', '0'),
        ('_', '-'),
        ('+', '='),
        ('{', '['),
        ('}', ']'),
        ('|', '\\'),
        (':', ';'),
        ('"', '\''),
        ('<', ','),
        ('>', '.'),
        ('?', '/'),
    ];
    if c.is_ascii_uppercase() {
        return Some((c.to_ascii_lowercase(), true));
    }
    if let Some(&(_, base)) = SHIFTED.iter().find(|(s, _)| *s == c) {
        return Some((base, true));
    }
    (c.is_ascii_graphic() || c == ' ' || c == '\n' || c == '\t').then_some((c, false))
}

/// Key events `Keyboard.SimulateUsAsciiTextEntry` produces for `text`: a
/// port of `input_helper`'s `derive_key_sequence`
/// (`src/ui/testing/input_helper/src/lib.rs`), which sends one report per
/// character (plus a release report when Shift changes or a key repeats, and
/// a final empty one), counted as the differences between reports.
pub fn text_key_events(text: &str) -> u64 {
    const SHIFT: char = '\u{0}';
    let mut reports: Vec<Vec<char>> = Vec::new();
    let mut shift = false;
    let mut last: Option<Option<char>> = None; // Some(None) = "release first"
    for c in text.chars() {
        let Some((key, needs_shift)) = us_stroke(c) else { continue };
        if needs_shift != shift {
            shift = needs_shift;
            last = Some(None);
        } else if last == Some(Some(key)) {
            last = Some(None);
        }
        let shift_set = if shift { vec![SHIFT] } else { vec![] };
        if last == Some(None) {
            reports.push(shift_set.clone());
        }
        last = Some(Some(key));
        let mut r = vec![key];
        r.extend(shift_set);
        reports.push(r);
    }
    reports.push(Vec::new());
    let mut held: Vec<char> = Vec::new();
    let mut n = 0u64;
    for r in reports {
        n += r.iter().filter(|k| !held.contains(k)).count() as u64;
        n += held.iter().filter(|k| !r.contains(k)).count() as u64;
        held = r;
    }
    n
}

/// Parse and lower in one go.
#[cfg(test)]
pub fn compile(script: &str, mod_key: Key) -> Result<Vec<Action>, String> {
    compile_with_expect(script, mod_key).map(|(actions, _)| actions)
}

/// Parse, lower, and say what the WM should show afterwards (T2).
pub fn compile_with_expect(script: &str, mod_key: Key) -> Result<(Vec<Action>, Expect), String> {
    let steps = parse(script, mod_key)?;
    if steps.is_empty() {
        return Err("empty script".into());
    }
    let mut l = Lowerer::new();
    for s in &steps {
        l.step(s);
    }
    let pointer = l.pos;
    let actions = l.finish();
    let expect = Expect {
        pointer,
        buttons: 0,
        mouse: actions.iter().any(|a| matches!(a, Action::Mouse { .. })),
        key_events: key_events(&actions),
    };
    Ok((actions, expect))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOD: Key = Key::LeftAlt;

    fn compile_ok(s: &str) -> Vec<Action> {
        compile(s, MOD).unwrap_or_else(|e| panic!("{e}"))
    }

    fn keys(a: &[Key]) -> Action {
        Action::Keys(a.to_vec())
    }

    fn mv(buttons: &[Button], dx: i64, dy: i64) -> Action {
        Action::Mouse { buttons: buttons.to_vec(), dx, dy, scroll_v: 0, scroll_h: 0 }
    }

    fn homing() -> Vec<Action> {
        vec![mv(&[], -MAX_MOVE, -MAX_MOVE); HOME_REPORTS]
    }

    #[test]
    fn media_presses_a_volume_key() {
        assert_eq!(compile_ok("media volume_up"), vec![Action::Media(MediaButton::VolumeUp)]);
        assert_eq!(compile_ok("media VolumeDown"), vec![Action::Media(MediaButton::VolumeDown)]);
        assert!(compile("media mute", MOD).is_err(), "no speaker mute on the media-button path");
        assert!(compile("media", MOD).is_err());
    }

    #[test]
    fn key_names_cover_the_wm_bindings_and_aliases() {
        for (name, key) in [
            ("a", Key::A),
            ("Z", Key::Z),
            ("7", Key::Key7),
            ("Up", Key::Up),
            ("esc", Key::Escape),
            ("LEFTALT", Key::LeftAlt),
            ("shift", Key::LeftShift),
            ("Ctrl", Key::LeftCtrl),
            ("super", Key::LeftMeta),
            ("f12", Key::F12),
            ("grave", Key::GraveAccent),
            ("enter", Key::Enter),
            ("power", Key::Power),
        ] {
            assert_eq!(parse_key(name, MOD), Some(key), "{name}");
        }
        assert_eq!(parse_key("mod", Key::LeftMeta), Some(Key::LeftMeta));
        assert_eq!(parse_key("nope", MOD), None);
        assert_eq!(parse_key("", MOD), None);
    }

    #[test]
    fn chord_presses_in_order_and_releases_in_reverse() {
        use Key::*;
        assert_eq!(
            compile_ok("chord Mod+Shift+L"),
            vec![
                keys(&[LeftAlt]),
                keys(&[LeftAlt, LeftShift]),
                keys(&[LeftAlt, LeftShift, L]),
                keys(&[LeftAlt, LeftShift]),
                keys(&[LeftAlt]),
                keys(&[]),
            ]
        );
    }

    #[test]
    fn a_chord_under_a_held_modifier_leaves_it_held() {
        use Key::*;
        assert_eq!(
            compile_ok("down Mod; chord Mod+Up; up Mod"),
            vec![keys(&[LeftAlt]), keys(&[LeftAlt, Up]), keys(&[LeftAlt]), keys(&[])]
        );
    }

    #[test]
    fn finish_releases_held_keys_and_buttons() {
        let a = compile_ok("down Mod; press right");
        assert_eq!(a[0], keys(&[Key::LeftAlt]));
        assert_eq!(a[1], mv(&[Button::Right], 0, 0));
        assert_eq!(a[a.len() - 2], keys(&[]));
        assert_eq!(a[a.len() - 1], mv(&[], 0, 0));
    }

    #[test]
    fn nothing_held_means_nothing_appended() {
        assert_eq!(compile_ok("key a"), vec![keys(&[Key::A]), keys(&[])]);
    }

    #[test]
    fn move_homes_once_then_moves_relative_in_chunks() {
        let mut want = homing();
        want.extend([mv(&[], 1000, 1000), mv(&[], 500, 80)]);
        want.extend([mv(&[], -1000, 0), mv(&[], -400, 0)]);
        assert_eq!(compile_ok("move 1500 1080; move 100 1080"), want);
    }

    #[test]
    fn a_move_to_the_current_point_sends_nothing() {
        let mut want = homing();
        want.push(mv(&[], 10, 10));
        assert_eq!(compile_ok("move 10 10; move 10 10"), want);
    }

    #[test]
    fn rmove_before_homing_does_not_invent_a_position() {
        let mut want = vec![mv(&[], 5, -5)];
        want.extend(homing());
        want.push(mv(&[], 1, 1));
        assert_eq!(compile_ok("rmove 5 -5; move 1 1"), want);
    }

    #[test]
    fn click_moves_then_presses_and_releases() {
        let mut want = homing();
        want.extend([mv(&[], 3, 4), mv(&[Button::Left], 0, 0), mv(&[], 0, 0)]);
        assert_eq!(compile_ok("click 3 4"), want);
        assert_eq!(compile_ok("click right"), vec![mv(&[Button::Right], 0, 0), mv(&[], 0, 0)]);
        // Two numbers are a point, not a button and half a point.
        assert!(matches!(
            parse("click 1 2", MOD).unwrap()[0],
            Step::Click { button: Button::Left, at: Some((1, 2)) }
        ));
        assert!(matches!(
            parse("click 2 10 20", MOD).unwrap()[0],
            Step::Click { button: Button::Right, at: Some((10, 20)) }
        ));
    }

    #[test]
    fn drag_holds_the_button_and_lands_exactly_on_target() {
        let a = compile_ok("drag 100 100 110 103 3 0");
        let mut x = 0i64;
        let mut y = 0i64;
        let mut seen_down = false;
        for act in &a {
            if let Action::Mouse { buttons, dx, dy, .. } = act {
                x = (x + dx).max(0);
                y = (y + dy).max(0);
                if seen_down && !buttons.is_empty() {
                    assert_eq!(buttons, &[Button::Left]);
                }
                seen_down |= !buttons.is_empty();
            }
        }
        assert_eq!((x, y), (110, 103));
        // Press after reaching `from`, release last.
        let tail = &a[a.len() - 4..];
        assert_eq!(
            tail,
            &[
                mv(&[Button::Left], 3, 1),
                mv(&[Button::Left], 3, 1),
                mv(&[Button::Left], 4, 1),
                mv(&[], 0, 0)
            ]
        );
    }

    #[test]
    fn drag_paces_its_moves() {
        let a = compile_ok("drag 0 0 10 0 2 16");
        assert_eq!(a.iter().filter(|x| **x == Action::Wait(16)).count(), 2);
    }

    /// S6d: the press settles before the first move.
    #[test]
    fn a_paced_drag_lets_its_press_settle() {
        let a = compile_ok("drag 0 0 10 0 2 16");
        let press = a
            .iter()
            .position(|x| matches!(x, Action::Mouse { buttons, .. } if !buttons.is_empty()))
            .unwrap();
        assert_eq!(a[press + 1], Action::Wait(PRESS_SETTLE_MS));
        // An unpaced drag stays unpaced.
        assert!(!compile_ok("drag 0 0 10 0 2 0").contains(&Action::Wait(PRESS_SETTLE_MS)));
    }

    #[test]
    fn type_keeps_spaces_and_strips_one_pair_of_quotes() {
        assert_eq!(compile_ok("type hello  world"), vec![Action::Text("hello  world".into())]);
        assert_eq!(compile_ok("type \"a b\""), vec![Action::Text("a b".into())]);
        assert_eq!(compile_ok("type 'x'"), vec![Action::Text("x".into())]);
        assert!(compile("type", MOD).is_err());
        assert!(compile("type caf\u{e9}", MOD).is_err());
    }

    #[test]
    fn steps_split_on_semicolons_and_newlines() {
        let s = parse("key a;\n key b\n\n;key c", MOD).unwrap();
        assert_eq!(s, vec![Step::Key(Key::A), Step::Key(Key::B), Step::Key(Key::C)]);
    }

    #[test]
    fn errors_name_the_step() {
        let e = compile("key a; chord Mod+Nope", MOD).unwrap_err();
        assert!(e.starts_with("step 2 `chord Mod+Nope`"), "{e}");
        assert!(compile("move -1 3", MOD).is_err());
        assert!(compile("drag 1 2 3", MOD).is_err());
        assert!(compile("drag 1 2 3 4 0", MOD).is_err());
        assert!(compile("frobnicate", MOD).is_err());
        assert!(compile(" ; ", MOD).is_err());
    }

    #[test]
    fn scroll_and_wait() {
        assert_eq!(
            compile_ok("press; scroll -3 1; wait 5"),
            vec![
                mv(&[Button::Left], 0, 0),
                Action::Mouse {
                    buttons: vec![Button::Left],
                    dx: 0,
                    dy: 0,
                    scroll_v: -3,
                    scroll_h: 1
                },
                Action::Wait(5),
                mv(&[], 0, 0),
            ]
        );
    }

    #[test]
    fn expect_names_the_final_pointer_and_counts_key_events() {
        let (_, e) = compile_with_expect("move 400 300; chord Mod+Shift+L; key a", MOD).unwrap();
        assert_eq!(e.pointer, Some((400, 300)));
        assert_eq!(e.key_events, 6 + 2);
        assert_eq!(e.line(), "expect mouse=400,300 buttons=0x0 keys=8");
        let (_, e) = compile_with_expect("rmove 5 5", MOD).unwrap();
        assert_eq!(e.line(), "expect mouse=? buttons=0x0 keys=0");
        let (_, e) = compile_with_expect("key Escape", MOD).unwrap();
        assert_eq!(e.line(), "expect mouse=- buttons=0x0 keys=2");
    }

    #[test]
    fn canonical_masks_match_the_wm() {
        assert_eq!(canonical_mask(&[Button::Left]), 0x2);
        assert_eq!(canonical_mask(&[Button::Right, Button::Middle]), 0xc);
    }

    #[test]
    fn text_key_events_follow_input_helper() {
        // One key per character, pressed and released: 2 events each.
        assert_eq!(text_key_events("ab"), 4);
        // "a" then "a" again needs a release report in between; still two
        // events per character.
        assert_eq!(text_key_events("aa"), 4);
        // "A": Shift down, a down, then both up -- 4.
        assert_eq!(text_key_events("A"), 4);
        // "Ab": shift+a, then a release report (shift changes), then b.
        assert_eq!(text_key_events("Ab"), 6);
        // A shifted symbol is typed on its base key.
        assert_eq!(text_key_events("!"), 4);
        assert_eq!(text_key_events(""), 0);
    }

    #[test]
    fn redundant_presses_and_releases_send_nothing() {
        assert_eq!(compile_ok("release; up a"), Vec::<Action>::new());
    }
}
