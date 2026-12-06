// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S6d: a drag across windows, as a pure state machine
//! (documentation/s6d_cross_app_dnd.md section 4.3).
//!
//! The window manager owns the pointer for the whole drag. Each pointer
//! event says which window (if any) is under it; this machine says which
//! `DragTarget` calls to make, keeps at most one call outstanding per target
//! (motion is coalesced), drops answers from a target the drag has left
//! (generations), and decides what a release means. The Flatland and FIDL
//! halves live in `drag_session.rs`.

use super::TileId;

/// What a drag carries (`camellia.window.DragKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Data,
    Files,
}

/// A target's answer: would a drop here be taken, and how.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Acceptance {
    pub accepted: bool,
    /// `DragActions` bits.
    pub action: u32,
    /// A shell surface's answer: the app a `FILES` drop there opens in.
    pub app: Option<String>,
}

/// A window under the pointer: its tile, its app, and the pointer in the
/// window's view coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Over {
    pub tile: TileId,
    pub app: Option<String>,
    pub x: f64,
    pub y: f64,
    /// A shell surface (the dock), asked which app a `FILES` drop opens in.
    pub shell: bool,
}

/// A `DragTarget` call to make. `generation` comes back with the answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    Enter { tile: TileId, x: f64, y: f64, same_app: bool, generation: u64 },
    Motion { tile: TileId, x: f64, y: f64, generation: u64 },
    Leave { tile: TileId },
    Drop { tile: TileId, x: f64, y: f64, generation: u64 },
}

/// What a release does.
#[derive(Clone, Debug, PartialEq)]
pub enum Release {
    /// Call `Drop` on the target; the outcome waits for its answer.
    /// `other_app`: the data is read from the clipboard's drag slot, so the
    /// clipboard must be told the target first.
    Drop { call: Call, other_app: bool, action: u32 },
    /// `FILES` on another app, or on its dock icon: the source opens them
    /// there. `leave` ends the dock's highlight.
    OpenIn { app: String, leave: Option<Call> },
    /// Nothing takes it.
    Cancel { leave: Option<Call> },
}

/// How a `DragTarget` call is talked to while it is outstanding.
#[derive(Clone, Debug, PartialEq)]
struct Target {
    tile: TileId,
    app: Option<String>,
    /// A shell surface: its answer names the app (`Acceptance::app`).
    shell: bool,
    /// Whether the WM talks to this window at all (a `FILES` drag over
    /// another app does not: the drop is Open With).
    called: bool,
    acceptance: Acceptance,
    in_flight: bool,
    pending: Option<(f64, f64)>,
    last: (f64, f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drag {
    pub source: TileId,
    pub source_app: Option<String>,
    pub kind: Kind,
    /// `DragActions` bits the source allows.
    pub actions: u32,
    /// `FILES`: the apps that open these files' types (from the source).
    pub accepting_apps: Vec<String>,
    target: Option<Target>,
    generation: u64,
}

impl Drag {
    pub fn new(
        source: TileId,
        source_app: Option<String>,
        kind: Kind,
        actions: u32,
        accepting_apps: Vec<String>,
    ) -> Self {
        Drag { source, source_app, kind, actions, accepting_apps, target: None, generation: 0 }
    }

    fn same_app(&self, app: &Option<String>) -> bool {
        app.is_some() && *app == self.source_app
    }

    /// The tile currently under the drag, if any.
    #[cfg(test)]
    pub fn target(&self) -> Option<&TileId> {
        self.target.as_ref().map(|t| &t.tile)
    }

    /// Whether a drop where the drag is now would be taken (the icon's state).
    pub fn accepted(&self) -> bool {
        self.target.as_ref().is_some_and(|t| t.acceptance.accepted)
    }

    /// G4b: whether that drop would be a copy (the target's answer has
    /// `DragActions.COPY`), for the cursor: `copy` rather than `move`.
    pub fn accepted_as_copy(&self) -> bool {
        self.target
            .as_ref()
            .is_some_and(|t| t.acceptance.accepted && t.acceptance.action & COPY != 0)
    }

    /// The pointer moved; `over` is the window under it (None: no window, or
    /// a surface that is not a drop target).
    pub fn moved(&mut self, over: Option<Over>) -> Vec<Call> {
        let mut calls = Vec::new();
        let same_tile = matches!((&self.target, &over), (Some(t), Some(o)) if t.tile == o.tile);
        if same_tile {
            let o = over.unwrap();
            let generation = self.generation;
            let t = self.target.as_mut().unwrap();
            t.last = (o.x, o.y);
            if !t.called {
                return calls;
            }
            if t.in_flight {
                t.pending = Some((o.x, o.y));
            } else {
                t.in_flight = true;
                calls.push(Call::Motion { tile: o.tile, x: o.x, y: o.y, generation });
            }
            return calls;
        }
        if let Some(old) = self.target.take() {
            if old.called {
                calls.push(Call::Leave { tile: old.tile });
            }
        }
        self.generation += 1;
        let Some(o) = over else { return calls };
        let same_app = self.same_app(&o.app) && !o.shell;
        let files_elsewhere = self.kind == Kind::Files && !same_app && !o.shell;
        let acceptance = if files_elsewhere {
            let accepted =
                o.app.as_ref().is_some_and(|a| self.accepting_apps.iter().any(|x| x == a));
            Acceptance { accepted, action: if accepted { COPY } else { 0 }, app: None }
        } else {
            Acceptance::default()
        };
        self.target = Some(Target {
            tile: o.tile.clone(),
            app: o.app.clone(),
            shell: o.shell,
            called: !files_elsewhere,
            acceptance,
            in_flight: !files_elsewhere,
            pending: None,
            last: (o.x, o.y),
        });
        if !files_elsewhere {
            calls.push(Call::Enter {
                tile: o.tile,
                x: o.x,
                y: o.y,
                same_app,
                generation: self.generation,
            });
        }
        calls
    }

    /// A target answered `Enter` or `Motion` (or did not in time: `None`,
    /// taken as "not accepting"). A stale answer, from a target the drag has
    /// since left, is ignored. Returns the coalesced motion to send next.
    pub fn answered(&mut self, generation: u64, acceptance: Option<Acceptance>) -> Option<Call> {
        if generation != self.generation {
            return None;
        }
        let accepting = &self.accepting_apps;
        let t = self.target.as_mut()?;
        t.in_flight = false;
        t.acceptance = acceptance.unwrap_or_default();
        if t.shell {
            // The dock names the app; it accepts only if that app opens
            // these files (the source's hint).
            t.acceptance.accepted =
                t.acceptance.app.as_ref().is_some_and(|a| accepting.iter().any(|x| x == a));
        }
        let (x, y) = t.pending.take()?;
        t.in_flight = true;
        Some(Call::Motion { tile: t.tile.clone(), x, y, generation })
    }

    /// The button came up. A window the drag talks to is always sent the
    /// `Drop`: its last answer may be for an earlier position (a motion in
    /// flight, or coalesced away, at the moment of release -- found on
    /// FEMU), and the target checks the drop's own point, refusing it when
    /// nothing there takes it. A `FILES` drag over another app is the WM's to
    /// decide, from the source's hint.
    pub fn released(&mut self) -> Release {
        let Some(t) = self.target.take() else { return Release::Cancel { leave: None } };
        if !t.called {
            return match (t.acceptance.accepted, t.app) {
                (true, Some(app)) => Release::OpenIn { app, leave: None },
                _ => Release::Cancel { leave: None },
            };
        }
        if t.shell {
            let leave = Some(Call::Leave { tile: t.tile });
            return match (t.acceptance.accepted, t.acceptance.app) {
                (true, Some(app)) => Release::OpenIn { app, leave },
                _ => Release::Cancel { leave },
            };
        }
        let other_app = !self.same_app(&t.app);
        let (x, y) = t.last;
        // The action reported if the target takes it: its own choice when it
        // has answered for this point, else the source's (copy first).
        let action = if t.acceptance.accepted && t.acceptance.action != 0 {
            t.acceptance.action
        } else if self.actions & COPY != 0 {
            COPY
        } else {
            self.actions & !COPY
        };
        Release::Drop {
            call: Call::Drop { tile: t.tile, x, y, generation: self.generation },
            other_app,
            action,
        }
    }

    /// Escape, the source going away, a curtain: the `Leave` to send.
    pub fn cancel(&mut self) -> Option<Call> {
        let t = self.target.take()?;
        t.called.then_some(Call::Leave { tile: t.tile })
    }

    /// A window went away: if it is the target, forget it (no `Leave` to a
    /// dead window). Returns whether it was the source (the drag must end).
    pub fn window_gone(&mut self, tile: &TileId) -> bool {
        if self.target.as_ref().is_some_and(|t| &t.tile == tile) {
            self.target = None;
            self.generation += 1;
        }
        &self.source == tile
    }
}

/// `DragActions.COPY`.
pub const COPY: u32 = 0x1;
/// `DragActions.MOVE`.
#[cfg(test)]
pub const MOVE: u32 = 0x2;

#[cfg(test)]
mod tests {
    use super::*;

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn over(tile: &str, app: &str, x: f64, y: f64) -> Option<Over> {
        Some(Over { tile: tid(tile), app: Some(app.into()), x, y, shell: false })
    }

    fn dock(x: f64) -> Option<Over> {
        Some(Over { tile: tid("shell:dock"), app: None, x, y: 10.0, shell: true })
    }

    fn data_drag() -> Drag {
        Drag::new(tid("src"), Some("edit".into()), Kind::Data, COPY | MOVE, vec![])
    }

    fn yes() -> Option<Acceptance> {
        Some(Acceptance { accepted: true, action: COPY, app: None })
    }

    #[test]
    fn entering_a_window_calls_enter_and_motion_waits_for_the_answer() {
        let mut d = data_drag();
        let calls = d.moved(over("t", "settings", 1.0, 2.0));
        assert_eq!(
            calls,
            [Call::Enter { tile: tid("t"), x: 1.0, y: 2.0, same_app: false, generation: 1 }]
        );
        // In flight: two moves coalesce into the last.
        assert!(d.moved(over("t", "settings", 3.0, 3.0)).is_empty());
        assert!(d.moved(over("t", "settings", 4.0, 5.0)).is_empty());
        assert!(!d.accepted());
        let next = d.answered(1, yes());
        assert_eq!(next, Some(Call::Motion { tile: tid("t"), x: 4.0, y: 5.0, generation: 1 }));
        assert!(d.accepted());
        // Nothing pending after that answer.
        assert_eq!(d.answered(1, yes()), None);
        assert_eq!(
            d.moved(over("t", "settings", 6.0, 6.0)),
            [Call::Motion { tile: tid("t"), x: 6.0, y: 6.0, generation: 1 }]
        );
    }

    #[test]
    fn crossing_windows_leaves_then_enters_and_drops_stale_answers() {
        let mut d = data_drag();
        d.moved(over("a", "settings", 1.0, 1.0));
        let calls = d.moved(over("b", "files", 2.0, 2.0));
        assert_eq!(
            calls,
            [
                Call::Leave { tile: tid("a") },
                Call::Enter { tile: tid("b"), x: 2.0, y: 2.0, same_app: false, generation: 2 },
            ]
        );
        // a's late answer does not count for b.
        assert_eq!(d.answered(1, yes()), None);
        assert!(!d.accepted());
        assert_eq!(d.moved(None), [Call::Leave { tile: tid("b") }]);
        assert_eq!(d.target(), None);
    }

    #[test]
    fn the_source_window_is_a_target_too() {
        let mut d = data_drag();
        let calls = d.moved(over("src", "edit", 5.0, 5.0));
        assert!(matches!(calls[0], Call::Enter { same_app: true, .. }));
        d.answered(1, yes());
        match d.released() {
            Release::Drop { other_app, call: Call::Drop { x, y, .. }, .. } => {
                assert!(!other_app);
                assert_eq!((x, y), (5.0, 5.0));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_drop_on_another_app_reads_the_clipboard() {
        let mut d = data_drag();
        d.moved(over("t", "settings", 1.0, 1.0));
        d.answered(1, Some(Acceptance { accepted: true, action: MOVE, app: None }));
        assert!(matches!(d.released(), Release::Drop { other_app: true, action: MOVE, .. }));
    }

    #[test]
    fn a_release_over_nothing_cancels() {
        let mut d = data_drag();
        assert_eq!(d.released(), Release::Cancel { leave: None });
    }

    /// Found on FEMU: the answer for the point of release was still on its
    /// way. The target decides at the drop, from the drop's own point.
    #[test]
    fn a_release_over_a_window_always_asks_it() {
        let mut d = data_drag();
        d.moved(over("t", "settings", 1.0, 1.0));
        d.answered(1, Some(Acceptance::default()));
        // Moved onto a target; that motion is in flight at release.
        d.moved(over("t", "settings", 9.0, 9.0));
        match d.released() {
            Release::Drop { call: Call::Drop { x, y, .. }, action, .. } => {
                assert_eq!((x, y), (9.0, 9.0));
                assert_eq!(action, COPY, "the source's action, copy first");
            }
            other => panic!("{other:?}"),
        }
        // A move-only source reports move.
        let mut d = Drag::new(tid("src"), Some("edit".into()), Kind::Data, MOVE, vec![]);
        d.moved(over("t", "settings", 1.0, 1.0));
        assert!(matches!(d.released(), Release::Drop { action: MOVE, .. }));
    }

    #[test]
    fn files_over_another_app_open_there_without_calling_it() {
        let mut d = Drag::new(
            tid("files"),
            Some("org.files".into()),
            Kind::Files,
            COPY | MOVE,
            vec!["org.edit".into()],
        );
        assert!(d.moved(over("e", "org.edit", 1.0, 1.0)).is_empty());
        assert!(d.accepted());
        assert!(d.moved(over("e", "org.edit", 2.0, 2.0)).is_empty());
        assert_eq!(d.released(), Release::OpenIn { app: "org.edit".into(), leave: None });

        // An app that does not open these types does not accept.
        let mut d = Drag::new(tid("files"), Some("org.files".into()), Kind::Files, COPY, vec![]);
        d.moved(over("h", "org.hello", 1.0, 1.0));
        assert!(!d.accepted());
        assert_eq!(d.released(), Release::Cancel { leave: None });

        // Inside Files itself the drag is an ordinary local one.
        let mut d = Drag::new(tid("files"), Some("org.files".into()), Kind::Files, MOVE, vec![]);
        assert!(matches!(
            d.moved(over("files", "org.files", 1.0, 1.0))[..],
            [Call::Enter { same_app: true, .. }]
        ));
    }

    #[test]
    fn cancelling_and_windows_going_away() {
        let mut d = data_drag();
        d.moved(over("t", "settings", 1.0, 1.0));
        assert_eq!(d.cancel(), Some(Call::Leave { tile: tid("t") }));
        assert_eq!(d.cancel(), None);

        let mut d = data_drag();
        d.moved(over("t", "settings", 1.0, 1.0));
        assert!(!d.window_gone(&tid("t")), "the target is not the source");
        assert_eq!(d.target(), None);
        assert_eq!(d.answered(1, yes()), None, "its answer is stale");
        assert!(d.window_gone(&tid("src")), "the source going ends the drag");
    }

    /// Drops on the shell: a files drag over the dock asks it which icon is
    /// under the pointer; the drop opens the files in that app if the app
    /// opens them.
    #[test]
    fn files_on_a_dock_icon_open_in_its_app() {
        let mut d = Drag::new(
            tid("files"),
            Some("org.files".into()),
            Kind::Files,
            COPY | MOVE,
            vec!["org.edit".into()],
        );
        assert!(matches!(
            d.moved(dock(5.0))[..],
            [Call::Enter { same_app: false, generation: 1, .. }]
        ));
        let icon =
            |app: &str| Some(Acceptance { accepted: true, action: COPY, app: Some(app.into()) });
        // Over the Hello icon: Hello does not open these files.
        d.answered(1, icon("org.hello"));
        assert!(!d.accepted());
        // Over the Text Editor's icon.
        assert!(matches!(d.moved(dock(9.0))[..], [Call::Motion { .. }]));
        d.answered(1, icon("org.edit"));
        assert!(d.accepted());
        assert_eq!(
            d.released(),
            Release::OpenIn {
                app: "org.edit".into(),
                leave: Some(Call::Leave { tile: tid("shell:dock") })
            }
        );

        // Released between icons: nothing opens, the dock is told to let go.
        let mut d = Drag::new(tid("files"), Some("org.files".into()), Kind::Files, COPY, vec![]);
        d.moved(dock(1.0));
        d.answered(1, Some(Acceptance::default()));
        assert_eq!(
            d.released(),
            Release::Cancel { leave: Some(Call::Leave { tile: tid("shell:dock") }) }
        );
    }
}
