// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S3.5: the puppet asks for file dialogs as an app does, through
//! libcosmic's `cosmic::dialog::file_chooser` and the runtime's client
//! (S3.4 called `camellia.files.FileChooser` itself). It reads what it
//! opened and writes what it saved, through the URL it was given.

use std::sync::OnceLock;

use cosmic::dialog::file_chooser::{self, Error};
use cosmic::iced::Task;
use fuchsia_inspect::{Property as _, StringProperty};
use url::Url;

/// The puppet's own folder (`/documents`, as an app's), holding `hello.txt`.
const DOCUMENTS: &str = "/documents";

/// What a save writes.
pub const SAVED: &str = "saved by the puppet";

/// `root/chooser`: `answer` is "" until an answer, then the picked URLs
/// (comma-separated) or the error; `contents` is what the puppet then read
/// from the (first) URL.
struct Report {
    _node: fuchsia_inspect::Node,
    answer: StringProperty,
    contents: StringProperty,
}

fn report() -> &'static Report {
    static R: OnceLock<Report> = OnceLock::new();
    R.get_or_init(|| {
        let node = fuchsia_inspect::component::inspector().root().create_child("chooser");
        Report {
            answer: node.create_string("answer", ""),
            contents: node.create_string("contents", ""),
            _node: node,
        }
    })
}

/// `hello.txt`, once: a later save may replace it.
fn stage() {
    let hello = format!("{DOCUMENTS}/hello.txt");
    if std::fs::metadata(&hello).is_err() {
        if let Err(e) = std::fs::write(&hello, "hello") {
            log::warn!("S3.5: staging {hello}: {e}");
        }
    }
}

fn render(error: &Error) -> String {
    match error {
        Error::Cancelled => "Cancelled".into(),
        // "the file chooser refused: Busy", ...
        Error::Open(why) | Error::Save(why) => why.to_string(),
        other => format!(
            "{other}: {}",
            std::error::Error::source(other).map(|s| s.to_string()).unwrap_or_default()
        ),
    }
}

async fn ask(save: bool, name: String) -> Result<Vec<Url>, Error> {
    if save {
        let response = file_chooser::save::Dialog::new()
            .title("Save".into())
            .file_name(name)
            .save_file()
            .await?;
        Ok(response.url().cloned().into_iter().collect())
    } else {
        let response = file_chooser::open::Dialog::new().title("Open").open_file().await?;
        Ok(vec![response.url().clone()])
    }
}

/// Ask; then write (a save) and read back what the URL names.
pub fn open<M: Send + 'static>(save: bool, name: String) -> Task<M> {
    // A new request: no answer yet.
    report().answer.set("");
    report().contents.set("");
    stage();
    Task::future(async move {
        let (answer, contents) = match ask(save, name).await {
            Ok(urls) => {
                let answer = urls.iter().map(Url::as_str).collect::<Vec<_>>().join(",");
                let contents = match urls.first().map(Url::to_file_path) {
                    Some(Ok(path)) => {
                        let written = if save { std::fs::write(&path, SAVED) } else { Ok(()) };
                        written
                            .and_then(|()| std::fs::read_to_string(&path))
                            .unwrap_or_else(|e| format!("ERROR: {}: {e}", path.display()))
                    }
                    _ => "ERROR: not a file URL".into(),
                };
                (answer, contents)
            }
            Err(e) => (render(&e), String::new()),
        };
        log::info!("S3.5: the chooser answered {answer}");
        report().contents.set(&contents);
        report().answer.set(&answer);
    })
    .discard()
}
