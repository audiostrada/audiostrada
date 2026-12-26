//! The web as the tests see it: each address answers what a test gave it, every other one
//! cannot be reached.

use std::io::Read as _;
use std::sync::{Mutex, MutexGuard, PoisonError};

use ureq::http::{Request, Response};
use ureq::middleware::MiddlewareNext;
use ureq::{Body, SendBody};

use crate::updates::Install;

struct Route {
    start: String,
    status: u16,
    body: Vec<u8>,
}

static ROUTES: Mutex<Vec<Route>> = Mutex::new(Vec::new());
static ASKED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
static ALONE: Mutex<()> = Mutex::new(());

thread_local! {
    /// How the copy under test was installed, when a test says so.
    pub(crate) static INSTALL: std::cell::Cell<Option<Install>> = const { std::cell::Cell::new(None) };
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Held by the tests sharing the TONE3000 sign-in and its port.
pub(crate) fn alone() -> MutexGuard<'static, ()> {
    lock(&ALONE)
}

/// What the addresses starting so answer from now on; the longest start wins.
pub(crate) fn answer(start: &str, status: u16, body: impl Into<Vec<u8>>) {
    let mut routes = lock(&ROUTES);
    routes.retain(|r| r.start != start);
    routes.push(Route {
        start: start.to_owned(),
        status,
        body: body.into(),
    });
}

/// The requests made to the addresses starting so, and what they sent.
pub(crate) fn asked(start: &str) -> Vec<(String, String)> {
    let mut asked = lock(&ASKED).clone();
    asked.retain(|a| a.0.starts_with(start));
    asked
}

pub(crate) fn serve(
    request: Request<SendBody<'_>>,
    next: MiddlewareNext<'_>,
) -> Result<Response<Body>, ureq::Error> {
    let url = request.uri().to_string();
    let found = {
        let routes = lock(&ROUTES);
        let route = routes.iter().filter(|r| url.starts_with(&r.start));
        route
            .max_by_key(|r| r.start.len())
            .map(|r| (r.status, r.body.clone()))
    };
    let Some((status, body)) = found else {
        return next.handle(request);
    };
    let mut sent = String::new();
    request
        .into_body()
        .into_reader()
        .read_to_string(&mut sent)?;
    lock(&ASKED).push((url, sent));
    let response = Response::builder().status(status);
    Ok(response.body(Body::builder().data(body))?)
}
