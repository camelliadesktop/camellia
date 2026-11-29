// Camellia S2 (B35's activation half): `dbus_activation` on Fuchsia, without
// D-Bus.
//
// Upstream delivers "open these files" and "activate" as
// `dbus_activation::Message`s from a zbus subscription, behind the
// `single-instance` feature. Fuchsia has no D-Bus, so this module, compiled as
// `dbus_activation` on Fuchsia, keeps the same `Message` and `Details` types
// (an app's `Application::dbus_activation` is the same code as on Linux) and
// replaces the transport with a source the Camellia runtime installs at
// bootstrap (`winit_fuchsia_runtime::documents`, which serves
// `camellia.files.DocumentHandler`), modelled on `theme::fuchsia`.
// See //src/camellia/documentation/s2_open_with.md §3.4.

use crate::ApplicationExt;
use iced::Subscription;
use iced_futures::futures::Stream;
use std::pin::Pin;
use std::sync::OnceLock;
use url::Url;

#[derive(Debug, Clone)]
pub struct Message<Action = String, Args = Vec<String>> {
    pub activation_token: Option<String>,
    pub desktop_startup_id: Option<String>,
    pub msg: Details<Action, Args>,
}

#[derive(Debug, Clone)]
pub enum Details<Action = String, Args = Vec<String>> {
    Activate,
    Open {
        url: Vec<Url>,
    },
    /// action can be deserialized as Flags
    ActivateAction {
        action: Action,
        args: Args,
    },
}

/// The files to open, one batch per `DocumentHandler.Open`. `Send` because
/// iced polls subscriptions on its executor.
pub type OpenStream = Pin<Box<dyn Stream<Item = Vec<Url>> + Send>>;

static SOURCE: OnceLock<Box<dyn Fn() -> OpenStream + Send + Sync>> = OnceLock::new();

/// Install the source. Once; a second call is ignored. The stream must
/// keep what was opened before the subscription first polled it (an app
/// started *for* a document gets it before its first frame).
pub fn set_open_source(subscribe: Box<dyn Fn() -> OpenStream + Send + Sync>) {
    let _ = SOURCE.set(subscribe);
}

/// The subscription `app/cosmic.rs` runs on Fuchsia in place of the zbus one.
pub fn subscription<App: ApplicationExt>() -> Subscription<crate::Action<App::Message>> {
    Subscription::run(open_actions::<App::Message>)
}

fn open_actions<M: Send + 'static>() -> impl Stream<Item = crate::Action<M>> + Send {
    use iced_futures::futures::{SinkExt, StreamExt};
    iced_futures::stream::channel(
        4,
        |mut output: iced_futures::futures::channel::mpsc::Sender<crate::Action<M>>| async move {
            let Some(subscribe) = SOURCE.get() else {
                // No source (an app outside Camellia's runtime): park rather
                // than end, so iced does not keep recreating the subscription.
                std::future::pending::<()>().await;
                return;
            };
            let mut opens = subscribe();
            while let Some(url) = opens.next().await {
                let message = Message {
                    activation_token: None,
                    desktop_startup_id: None,
                    msg: Details::Open { url },
                };
                let _ = output.send(crate::Action::DbusActivation(message)).await;
            }
        },
    )
}
