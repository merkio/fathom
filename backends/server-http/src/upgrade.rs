//! From an HTTP request to a WebSocket, and what a front end may send before it is known.
//!
//! The first message, the `Hello`, is read here by hand: one unfragmented text frame of at most
//! [`MAX_HELLO_BYTES`], and not a byte beyond it. Only when its token was accepted does the
//! connection get a WebSocket that takes large messages. So an unknown sender cannot make the
//! server hold more than that, and only so many may be waiting to say who they are.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::body::Body;
use axum::extract::Request;
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use hyper::upgrade::OnUpgrade;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;

/// The largest `Hello`.
pub(crate) const MAX_HELLO_BYTES: usize = 16 * 1024;
/// Connections that may be waiting to say `Hello` at once.
const MOST_WAITING: usize = 64;
/// And of those, from one address (behind a reverse proxy: all of them have its address).
const MOST_WAITING_FROM_ONE: usize = 16;

#[derive(Default)]
struct Count {
    total: usize,
    from: HashMap<IpAddr, usize>,
}

/// Counts the connections that are not yet accepted.
#[derive(Clone, Default)]
pub(crate) struct Waiting(Arc<Mutex<Count>>);

/// One place among them, given back when dropped.
pub(crate) struct Place {
    waiting: Waiting,
    from: IpAddr,
}

impl Waiting {
    fn lock(&self) -> MutexGuard<'_, Count> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `None`: there are too many already.
    pub(crate) fn enter(&self, from: IpAddr) -> Option<Place> {
        let mut count = self.lock();
        let of_this = count.from.get(&from).copied().unwrap_or(0);
        if count.total >= MOST_WAITING || of_this >= MOST_WAITING_FROM_ONE {
            return None;
        }
        count.total += 1;
        count.from.insert(from, of_this + 1);
        drop(count);
        Some(Place {
            waiting: self.clone(),
            from,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut count = self.waiting.lock();
        count.total -= 1;
        if let Some(of_this) = count.from.get_mut(&self.from) {
            *of_this -= 1;
            if *of_this == 0 {
                count.from.remove(&self.from);
            }
        }
    }
}

/// The answer that accepts a WebSocket request, and the connection once it was sent.
pub(crate) fn accept(mut request: Request) -> Result<(Response, OnUpgrade), Box<Response>> {
    let refuse = |why: &'static str| Box::new((StatusCode::BAD_REQUEST, why).into_response());
    let headers = request.headers();
    let has = |name: header::HeaderName, token: &str| {
        headers
            .get_all(name)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|v| v.trim().eq_ignore_ascii_case(token))
    };
    if request.method() != Method::GET
        || !has(header::CONNECTION, "upgrade")
        || !has(header::UPGRADE, "websocket")
        || !has(header::SEC_WEBSOCKET_VERSION, "13")
    {
        return Err(refuse("expected a WebSocket request"));
    }
    let Some(key) = headers.get(header::SEC_WEBSOCKET_KEY) else {
        return Err(refuse("the WebSocket key is missing"));
    };
    let accept = derive_accept_key(key.as_bytes());
    let Some(upgrade) = request.extensions_mut().remove::<OnUpgrade>() else {
        return Err(refuse("this connection cannot be upgraded"));
    };
    let response = Response::builder()
        .status(StatusCode::SWITCHING_PROTOCOLS)
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_ACCEPT, accept)
        .body(Body::empty())
        .map_err(|_| refuse("the WebSocket key is not usable"))?;
    Ok((response, upgrade))
}

/// Reads the first message and nothing after it.
pub(crate) async fn first_message(
    stream: &mut (impl AsyncRead + Unpin),
) -> Result<String, &'static str> {
    const WRONG: &str = "expected a Hello frame";
    const LARGE: &str = "the first message is too large";
    let gone = |_| WRONG;
    let mut head = [0u8; 2];
    stream.read_exact(&mut head).await.map_err(gone)?;
    // A whole text message in one frame, without extensions, masked as a client's must be.
    if head[0] != 0x81 || head[1] & 0x80 == 0 {
        return Err(WRONG);
    }
    let length = match head[1] & 0x7f {
        126 => usize::from(stream.read_u16().await.map_err(gone)?),
        127 => return Err(LARGE),
        short => usize::from(short),
    };
    if length > MAX_HELLO_BYTES {
        return Err(LARGE);
    }
    let mut mask = [0u8; 4];
    stream.read_exact(&mut mask).await.map_err(gone)?;
    let mut payload = vec![0; length];
    stream.read_exact(&mut payload).await.map_err(gone)?;
    for (byte, key) in payload.iter_mut().zip(mask.iter().cycle()) {
        *byte ^= key;
    }
    String::from_utf8(payload).map_err(|_| WRONG)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client's text frame.
    fn frame(first: u8, payload: &[u8]) -> Vec<u8> {
        let mask = [1u8, 2, 3, 4];
        let mut out = vec![first];
        match u8::try_from(payload.len()) {
            Ok(short) if short < 126 => out.push(0x80 | short),
            _ => {
                out.push(0x80 | 126);
                out.extend(
                    u16::try_from(payload.len())
                        .unwrap_or(u16::MAX)
                        .to_be_bytes(),
                );
            }
        }
        out.extend(mask);
        out.extend(payload.iter().zip(mask.iter().cycle()).map(|(b, k)| b ^ k));
        out
    }

    #[tokio::test]
    async fn exactly_the_first_frame_is_read() {
        for length in [0, 5, 125, 126, MAX_HELLO_BYTES] {
            let text = "a".repeat(length);
            let mut bytes = frame(0x81, text.as_bytes());
            bytes.extend(b"next");
            let mut stream = bytes.as_slice();
            assert_eq!(first_message(&mut stream).await, Ok(text), "{length}");
            assert_eq!(stream, b"next");
        }
    }

    #[tokio::test]
    async fn anything_else_is_refused_before_its_payload_is_read() {
        let large = frame(0x81, "a".repeat(MAX_HELLO_BYTES + 1).as_bytes());
        for (bytes, why) in [
            (large[..4].to_vec(), "too large"),
            (vec![0x81, 0xff, 0, 0, 0, 0, 4, 0, 0, 0], "too large"),
            (frame(0x82, b"binary"), "Hello"),
            (frame(0x01, b"the first of several"), "Hello"),
            (frame(0x89, b"ping"), "Hello"),
            (frame(0xc1, b"compressed"), "Hello"),
            (vec![0x81, 0x01, b'a'], "Hello"),
            (frame(0x81, &[0xff, 0xfe]), "Hello"),
            (vec![0x81], "Hello"),
        ] {
            let refused = first_message(&mut bytes.as_slice()).await;
            assert!(refused.is_err_and(|e| e.contains(why)), "{bytes:?}");
        }
    }

    #[test]
    fn only_so_many_may_wait() {
        let waiting = Waiting::default();
        let one = IpAddr::from([10, 0, 0, 1]);
        let mut places: Vec<_> = (0..MOST_WAITING_FROM_ONE)
            .filter_map(|_| waiting.enter(one))
            .collect();
        assert_eq!(places.len(), MOST_WAITING_FROM_ONE);
        assert!(waiting.enter(one).is_none());
        for address in 2..=200u8 {
            places.extend(waiting.enter(IpAddr::from([10, 0, 0, address])));
        }
        assert_eq!(places.len(), MOST_WAITING);
        places.pop();
        assert!(waiting.enter(IpAddr::from([10, 9, 9, 9])).is_some());
        drop(places);
        assert_eq!(waiting.lock().total, 0);
        assert!(waiting.lock().from.is_empty());
    }
}
