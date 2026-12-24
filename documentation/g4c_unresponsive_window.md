# G4c — A window that stops responding

Status: complete.

When an app's interface stops handling input, the pointer over its content turns
into the `wait` spinner, and turns back when the app recovers. Nothing else
changes.

## 1. What was already there

A close request has a deadline (`closing.rs`, 5 s): an app that neither closes nor
declines is closed anyway, and a second click on the close button closes at once.
So a hung app can always be closed, and a "Wait / Force quit" dialog would only
stand in the way of that. The System Monitor has Force Quit for an app without a
window to click.

## 2. The question and the answer

`WindowSelf.WatchPing(view_ref) -> ()` is a hanging get. The window manager answers it
to ask "are you there?"; **the next call is the "yes"**. No second method, and
nothing to number: at most one question is open at a time.

- **Asked only on input**: a press or a key sent to the window, when no
  question is open. Moving the pointer asks nothing, and an idle desktop sends none.
- **Answered from the interface's own thread.** The runtime's FIDL runs on a
  worker thread, which would say yes for a frozen window. The worker passes the
  question through winit's event queue (`winit_fuchsia::run_on_loop`) and calls `WatchPing` again only once
  the event loop has taken it out, which is the thread the app's `update` and
  `view` run on.
- **Only windows that ask are judged**, the rule of `WatchCloseRequested` and
  `WatchScale`. Chromium's and carnelian's never are.
- **One window per connection**, as for every other watch, so a client cannot fill
  the window manager with questions for views of its own making.

## 3. The judgement

Pure, in `render/responsive.rs`, one state per window:

| State | Becomes |
|---|---|
| quiet | on input: asked, at that time |
| asked | on the next call: quiet. After 3 s: not responding |
| not responding | on the next call: quiet |

The timer is one-shot, armed by the question. A parked window (minimized, or on
another workspace) gets no input, so it is never asked.

Over the body of a window that is not responding, `Wait` stands in for the cursor
the app asked for, so `hover::cursor_for` needs no new rule. Chrome keeps the
arrow, because the close button works. The pointer that typing hid comes back
with the spinner, and typing into such a window does not hide it.

## 4. Tests

- Unit (`render/responsive.rs`): the table above.
- T4 `a_hung_app_gets_the_spinner_until_it_recovers`: a puppet whose interface
  thread blocks shows the spinner after a click and loses it once it recovers;
  a healthy one never shows it, and no input means no question
  (`input/pings_total`).
