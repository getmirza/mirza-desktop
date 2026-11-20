//! Which speech engine a dictation uses.

use std::time::Duration;

use tokio::net::TcpStream;
use tokio::time::timeout;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Engine {
    #[default]
    Online,
    Offline,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Engine::Online => "online",
            Engine::Offline => "offline",
        }
    }
}

/// The offline engine is always one click away: `prefer_offline` is the user's choice.
/// When the chosen engine cannot work (no model yet, signed out, no network) the other
/// one takes over, so dictation never fails just because of a setting. The rule of the
/// Android keyboard (`chooseEngine`).
pub fn choose_engine(
    prefer_offline: bool,
    model_ready: bool,
    signed_in: bool,
    online: bool,
) -> Engine {
    if prefer_offline && model_ready {
        Engine::Offline
    } else if signed_in && online {
        Engine::Online
    } else if model_ready {
        Engine::Offline
    } else {
        // Nothing better: the online path explains what is wrong.
        Engine::Online
    }
}

/// True when the network's answer matters for [`choose_engine`]: only then is it worth
/// asking, since asking takes a moment.
pub fn network_matters(prefer_offline: bool, model_ready: bool, signed_in: bool) -> bool {
    !prefer_offline && model_ready && signed_in
}

/// The host and port of an `http(s)://` or `ws(s)://` address, for [`reachable`].
pub fn host_port(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    if authority.is_empty() {
        return None;
    }
    let has_port = authority
        .rsplit_once(':')
        .is_some_and(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
    if has_port {
        return Some(authority.to_string());
    }
    let port = match scheme {
        "https" | "wss" => 443,
        "http" | "ws" => 80,
        _ => return None,
    };
    Some(format!("{authority}:{port}"))
}

/// Whether a connection to `host_port` opens within `wait`. A machine with no network
/// fails at once (no address, no route); a slow network counts as down, and the
/// dictation then runs on this machine instead of waiting.
pub async fn reachable(host_port: &str, wait: Duration) -> bool {
    matches!(
        timeout(wait, TcpStream::connect(host_port)).await,
        Ok(Ok(_))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // The cases of the Android keyboard's EngineChoiceTest.
    #[test]
    fn offline_when_chosen_and_ready() {
        assert_eq!(choose_engine(true, true, true, true), Engine::Offline);
    }

    #[test]
    fn online_by_default() {
        assert_eq!(choose_engine(false, true, true, true), Engine::Online);
    }

    #[test]
    fn online_preferred_but_no_network_falls_back_to_the_model() {
        assert_eq!(choose_engine(false, true, true, false), Engine::Offline);
    }

    #[test]
    fn online_preferred_but_signed_out_falls_back_to_the_model() {
        assert_eq!(choose_engine(false, true, false, true), Engine::Offline);
    }

    #[test]
    fn offline_chosen_but_no_model_uses_online() {
        assert_eq!(choose_engine(true, false, true, true), Engine::Online);
    }

    #[test]
    fn nothing_available_keeps_the_online_error_path() {
        assert_eq!(choose_engine(true, false, false, false), Engine::Online);
    }

    #[test]
    fn the_network_is_asked_only_when_its_answer_changes_the_engine() {
        for prefer_offline in [false, true] {
            for model_ready in [false, true] {
                for signed_in in [false, true] {
                    let up = choose_engine(prefer_offline, model_ready, signed_in, true);
                    let down = choose_engine(prefer_offline, model_ready, signed_in, false);
                    assert_eq!(
                        up != down,
                        network_matters(prefer_offline, model_ready, signed_in),
                        "{prefer_offline} {model_ready} {signed_in}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_host_and_port_come_from_the_address() {
        assert_eq!(
            host_port("https://getmirza.ir/api/ai/v1").as_deref(),
            Some("getmirza.ir:443")
        );
        assert_eq!(
            host_port("http://127.0.0.1:8080/x").as_deref(),
            Some("127.0.0.1:8080")
        );
        assert_eq!(host_port("ws://localhost").as_deref(), Some("localhost:80"));
        assert_eq!(host_port("getmirza.ir"), None);
        assert_eq!(host_port("ftp://getmirza.ir"), None);
    }

    #[tokio::test]
    async fn an_open_port_is_reachable_and_a_closed_one_is_not() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        assert!(reachable(&address, Duration::from_secs(2)).await);
        drop(listener);
        assert!(!reachable(&address, Duration::from_secs(2)).await);
        // A name that cannot exist: no network looks like this.
        assert!(!reachable("no-such-host.invalid:443", Duration::from_secs(2)).await);
    }
}
