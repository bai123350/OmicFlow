use std::future::Future;
use tokio::sync::watch;

tokio::task_local! {
    static ACTIVE: watch::Receiver<bool>;
}

pub(crate) fn stopping() -> bool {
    ACTIVE.try_with(|flag| *flag.borrow()).unwrap_or(false)
}

pub(crate) async fn until_stopped<T>(
    mut flag: watch::Receiver<bool>,
    work: impl Future<Output = T>,
) -> Option<T> {
    ACTIVE
        .scope(flag.clone(), async move {
            tokio::select! {
                biased;
                _ = flag.wait_for(|stopped| *stopped) => None,
                result = work => Some(result),
            }
        })
        .await
}
