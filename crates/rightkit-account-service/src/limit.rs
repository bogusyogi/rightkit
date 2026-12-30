//! The time limit on calls a host makes for the service.

use std::future::{poll_fn, Future};
use std::pin::pin;
use std::task::Poll;

use crate::error::{Error, Result};

/// `work`, or an upstream failure once `limit` ends first.
pub(crate) async fn within<T>(
    work: impl Future<Output = Result<T>>,
    limit: impl Future<Output = ()>,
) -> Result<T> {
    let mut work = pin!(work);
    let mut limit = pin!(limit);
    poll_fn(|cx| {
        if let Poll::Ready(done) = work.as_mut().poll(cx) {
            return Poll::Ready(done);
        }
        limit.as_mut().poll(cx).map(|()| Err(Error::upstream()))
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::future::{pending, ready};
    use std::task::{Context, Waker};

    use super::*;

    fn poll_once<T>(call: impl Future<Output = Result<T>>) -> Poll<Result<T>> {
        pin!(call).poll(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn a_stalled_call_ends_and_an_answered_one_is_kept() {
        let stalled = poll_once(within(pending::<Result<u16>>(), ready(())));
        assert!(matches!(stalled, Poll::Ready(Err(e)) if e.status == 502));
        let answered = poll_once(within(ready(Ok(200)), ready(())));
        assert!(matches!(answered, Poll::Ready(Ok(200))));
        assert!(poll_once(within(pending::<Result<u16>>(), pending())).is_pending());
    }
}
