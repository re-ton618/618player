//! Asking a service on the web, through nsh's network stack: the same on
//! every system, with no program of the system's.

use std::time::Duration;

use nsh_core::platform::{HttpCache, HttpRequest};
use nsh_core::prelude::*;

/// How long an answer is waited for, all of it.
const PATIENCE: Duration = Duration::from_secs(30);
/// Why there was none when it took longer.
pub(crate) const NO_ANSWER: &str = "no answer in time";

/// Asks for what is at `url` as `agent`, whatever the answer's status; or
/// why there was none. It is fresh, and kept nowhere. Only with `elsewhere`
/// is a redirect to another address followed.
pub(crate) async fn get(url: String, agent: &str, elsewhere: bool) -> Result<HttpResponse, String> {
    let mut request = HttpRequest::get(url)
        .header("User-Agent", agent)
        .cache(HttpCache::NoStore);
    request.follow_redirects = elsewhere;
    tokio::select! {
        biased;
        response = fetch(request) => response,
        () = timer(PATIENCE) => Err(NO_ANSWER.to_owned()),
    }
}
