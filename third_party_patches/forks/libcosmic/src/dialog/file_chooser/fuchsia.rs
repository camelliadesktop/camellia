// Camellia S3.5 (B35): the file chooser back end on Fuchsia.
//
// Fuchsia has no XDG portal and no rfd. The system's picker
// (`camellia_file_chooser`) draws cosmic-files' dialog for every app over
// the folders the app hands it, through `camellia.files.FileChooser`. This
// module is the transport-free half: it turns a builder into a `Request`
// and hands it to a function the Camellia runtime installs at bootstrap
// (`winit_fuchsia_runtime::chooser`), the shape `dbus_activation_fuchsia.rs`
// and `theme::fuchsia` already have. libcosmic stays free of FIDL.
// See //src/camellia/documentation/s3_file_chooser.md §4.13.

use super::Error;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::OnceLock;
use url::Url;

/// A file filter, with the constructors of ashpd's (the portal back end's),
/// so code written for Linux builds unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[must_use]
pub struct FileFilter {
    label: String,
    globs: Vec<String>,
    mimetypes: Vec<String>,
}

impl FileFilter {
    pub fn new(label: &str) -> Self {
        Self { label: label.to_owned(), ..Self::default() }
    }

    /// Adds a glob pattern, such as `*.txt`.
    pub fn glob(mut self, pattern: &str) -> Self {
        self.globs.push(pattern.to_owned());
        self
    }

    /// Adds a mime type, such as `text/plain`.
    pub fn mimetype(mut self, mimetype: &str) -> Self {
        self.mimetypes.push(mimetype.to_owned());
        self
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn globs(&self) -> &[String] {
        &self.globs
    }

    pub fn mimetypes(&self) -> &[String] {
        &self.mimetypes
    }
}

/// A choice (an extra combo box or check box), with ashpd's constructors.
/// Accepted and not sent: the picker shows none (s3_file_chooser.md §4.8).
#[derive(Clone, Debug, Default)]
#[must_use]
pub struct Choice {
    id: String,
    label: String,
    initial_selection: String,
    options: Vec<(String, String)>,
}

impl Choice {
    pub fn new(id: &str, label: &str, initial_selection: &str) -> Self {
        Self {
            id: id.to_owned(),
            label: label.to_owned(),
            initial_selection: initial_selection.to_owned(),
            options: Vec::new(),
        }
    }

    pub fn boolean(id: &str, label: &str, state: bool) -> Self {
        Self::new(id, label, if state { "true" } else { "false" })
    }

    pub fn insert(mut self, key: &str, value: &str) -> Self {
        self.options.push((key.to_owned(), value.to_owned()));
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn initial_selection(&self) -> &str {
        &self.initial_selection
    }

    pub fn pairs(&self) -> &[(String, String)] {
        &self.options
    }
}

/// Why the picker could not answer, carried by `Error::Open`, `Error::Save`
/// and `Error::Response`.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{0}")]
pub struct DialogError(pub String);

/// What the dialog is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Open { folders: bool, multiple: bool },
    Save { file_name: Option<String> },
}

/// One request, as the runtime sends it.
#[derive(Clone, Debug)]
pub struct Request {
    pub kind: Kind,
    pub title: String,
    pub accept_label: Option<String>,
    /// Where to start, as a path in the app's namespace.
    pub directory: Option<PathBuf>,
    pub filters: Vec<FileFilter>,
    /// An index into `filters`.
    pub current_filter: Option<usize>,
}

/// What the runtime answers: the picked files as `file://` URLs in the app's
/// namespace.
pub type Answer = Pin<Box<dyn Future<Output = Result<Vec<Url>, Error>> + Send>>;

static CHOOSER: OnceLock<Box<dyn Fn(Request) -> Answer + Send + Sync>> = OnceLock::new();

/// Install the chooser. Once; a second call is ignored.
pub fn set_chooser(chooser: Box<dyn Fn(Request) -> Answer + Send + Sync>) {
    let _ = CHOOSER.set(chooser);
}

/// The portal's rule for the current filter: its index if it is one of the
/// filters, else appended to them.
pub(super) fn with_current(
    mut filters: Vec<FileFilter>,
    current: Option<FileFilter>,
) -> (Vec<FileFilter>, Option<usize>) {
    let index = current.map(|current| match filters.iter().position(|f| *f == current) {
        Some(i) => i,
        None => {
            filters.push(current);
            filters.len() - 1
        }
    });
    (filters, index)
}

pub(super) async fn ask(request: Request) -> Result<Vec<Url>, Error> {
    let Some(chooser) = CHOOSER.get() else {
        return Err(Error::Open(DialogError("no file chooser in this process".into())));
    };
    chooser(request).await
}

