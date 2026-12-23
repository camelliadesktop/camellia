//! A `tokio` backend.

/// A `tokio` executor.
pub type Executor = tokio::runtime::Runtime;

impl crate::Executor for Executor {
    fn new() -> Result<Self, futures::io::Error> {
        // Camellia: `Runtime::new()` is `new_multi_thread().enable_all()`,
        // which also starts the I/O driver (mio, over fdio's `poll(2)` on
        // Fuchsia) whenever tokio's `net` feature is compiled in -- and it
        // always is: tokio is one GN target and other in-tree consumers need
        // `net`, so the features unify. The I/O driver is left off on purpose
        // (DEBT22, src/camellia/documentation/debt22_tokio_io_driver.md):
        // Camellia apps reach the network and files through FIDL on
        // `fuchsia_async`, and mio on Fuchsia makes blocking sockets from its
        // own constructors and loses a half-closed stream's reads. (It used
        // to fail at start-up, "the futures executor could not be created",
        // measured 2026-09-05; that was libc's wrong `EFD_CLOEXEC`, fixed by
        // DEBT22's libc-efd-cloexec.patch, not a missing epoll.)
        //
        // Only the *time* driver is wanted here: it is what backs
        // `iced::time::every`, which is the whole reason this backend is
        // selected over `thread-pool`. One worker, because the main thread runs
        // the winit/iced loop and the Flatland session has its own
        // `fuchsia_async` executor on another thread -- this pool only carries
        // subscriptions and `Task::perform` futures.
        #[cfg(target_os = "fuchsia")]
        {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_time()
                .build()
        }
        #[cfg(not(target_os = "fuchsia"))]
        {
            tokio::runtime::Runtime::new()
        }
    }

    #[allow(clippy::let_underscore_future)]
    fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) {
        let _ = tokio::runtime::Runtime::spawn(self, future);
    }

    fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = tokio::runtime::Runtime::enter(self);
        f()
    }

    fn block_on<T>(&self, future: impl Future<Output = T>) -> T {
        self.block_on(future)
    }
}

pub mod time {
    //! Listen and react to time.
    use crate::MaybeSend;
    use crate::core::time::{Duration, Instant};
    use crate::subscription::Subscription;

    use futures::stream;

    /// Returns a [`Subscription`] that produces messages at a set interval.
    ///
    /// The first message is produced after a `duration`, and then continues to
    /// produce more messages every `duration` after that.
    pub fn every(duration: Duration) -> Subscription<Instant> {
        Subscription::run_with(duration, |duration| {
            use futures::stream::StreamExt;

            let start = tokio::time::Instant::now() + *duration;

            let mut interval = tokio::time::interval_at(start, *duration);
            interval.set_missed_tick_behavior(
                tokio::time::MissedTickBehavior::Skip,
            );

            let stream = {
                futures::stream::unfold(interval, |mut interval| async move {
                    Some((interval.tick().await, interval))
                })
            };

            stream.map(tokio::time::Instant::into_std).boxed()
        })
    }

    /// Returns a [`Subscription`] that runs the given async function at a
    /// set interval; producing the result of the function as output.
    pub fn repeat<F, T>(f: fn() -> F, interval: Duration) -> Subscription<T>
    where
        F: Future<Output = T> + MaybeSend + 'static,
        T: MaybeSend + 'static,
    {
        Subscription::run_with((f, interval), |(f, interval)| {
            let f = *f;
            let interval = *interval;

            stream::unfold(0, move |i| async move {
                if i > 0 {
                    tokio::time::sleep(interval).await;
                }

                Some((f().await, i + 1))
            })
        })
    }
}
