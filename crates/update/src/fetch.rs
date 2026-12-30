//! Reading the rule base from where it is published: its opening for a check, or all of it.

use std::io::Read;
use std::time::Duration;

use desilt_core::base::Base;
use ureq::http::Response;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body, Proxy};

const REPOSITORY: &str = "https://raw.githubusercontent.com/MoscaDotTo/Winapp2/master";
/// The comments a rule base opens with say its edition well within this many bytes.
pub(crate) const OPENING: usize = 256;
/// The rule base is under 2 MiB. More than this is not a rule base.
const LARGEST: u64 = 8 * 1024 * 1024;
const PATIENCE: Duration = Duration::from_secs(30);

/// Human-readable documentation. A link does not imply a separate update source.
#[must_use]
pub fn page(base: Base) -> Option<&'static str> {
    match base {
        Base::Winapp2 => Some("https://github.com/MoscaDotTo/Winapp2"),
        Base::Winapp3 => Some("https://github.com/MoscaDotTo/Winapp2/tree/master/Winapp3"),
        #[cfg(unix)]
        Base::System | Base::Applications => None,
        Base::Developer => {
            Some("https://github.com/Solganis/Desilt/blob/main/rules/README.md#developer-tools")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    #[error("the rule server did not answer in time")]
    Timeout,
    #[error("the rule base is larger than {0} bytes")]
    TooLarge(u64),
    #[error("the server of the rule base answered {0}")]
    Refused(u16),
    #[error("cannot reach the rule base: {0}")]
    Unreachable(String),
}

/// Where a rule base is read from over the network. Nothing is sent but the request for it,
/// which names the program and not its version.
#[derive(Debug)]
pub struct Source {
    base: Base,
    agent: Agent,
    url: String,
    largest: u64,
}

/// What `Source::at` is given besides the address.
struct Limits {
    https_only: bool,
    proxy: Option<Proxy>,
    largest: u64,
    patience: Duration,
}

impl Source {
    const fn official_file(base: Base) -> Option<&'static str> {
        match base {
            Base::Winapp2 => Some("Winapp2.ini"),
            Base::Winapp3 => Some("Winapp3/Winapp3.ini"),
            #[cfg(unix)]
            Base::System | Base::Applications => None,
            Base::Developer => None,
        }
    }

    /// Whether the rule base can be updated independently of Desilt.
    #[must_use]
    pub const fn can_update(base: Base) -> bool {
        Self::official_file(base).is_some()
    }

    /// Build an HTTPS source for the official rule file using the configured proxy.
    #[must_use]
    pub fn official(base: Base) -> Option<Self> {
        let file = Self::official_file(base)?;
        let limits = Limits {
            https_only: true,
            proxy: Proxy::try_from_env(),
            largest: LARGEST,
            patience: PATIENCE,
        };
        Some(Self::at(base, &format!("{REPOSITORY}/{file}"), limits))
    }

    fn at(base: Base, url: &str, limits: Limits) -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier);
        let config = Agent::config_builder()
            .https_only(limits.https_only)
            .max_redirects(0)
            .timeout_global(Some(limits.patience))
            .user_agent("desilt")
            .proxy(limits.proxy)
            .tls_config(tls.build());
        Self {
            base,
            agent: config.build().into(),
            url: url.to_owned(),
            largest: limits.largest,
        }
    }

    #[must_use]
    pub fn base(&self) -> Base {
        self.base
    }

    /// The first bytes of the rule base, enough for its edition. No more is read, whatever comes.
    /// They are asked for uncompressed, as the first bytes of a compressed one cannot be read.
    pub fn opening(&self) -> Result<Vec<u8>, FetchError> {
        let range = format!("bytes=0-{}", OPENING - 1);
        let asked = self.agent.get(&self.url).header("Range", range);
        let asked = asked.header("Accept-Encoding", "identity");
        let mut answer = answered(asked.call())?;
        let mut opening = Vec::new();
        let mut first = answer.body_mut().as_reader().take(OPENING as u64);
        let read = first.read_to_end(&mut opening);
        read.map_err(|error| FetchError::Unreachable(error.to_string()))?;
        Ok(opening)
    }

    /// The whole rule base. One that is larger than a rule base can be is refused while it is read.
    pub fn whole(&self) -> Result<Vec<u8>, FetchError> {
        let mut answer = answered(self.agent.get(&self.url).call())?;
        let body = answer.body_mut().with_config().limit(self.largest);
        body.read_to_vec().map_err(|error| match error {
            ureq::Error::BodyExceedsLimit(_) => FetchError::TooLarge(self.largest),
            other => told(other),
        })
    }
}

/// An answer that is not the file itself is a refusal, a redirect too: none is followed.
fn answered(called: Result<Response<Body>, ureq::Error>) -> Result<Response<Body>, FetchError> {
    let answer = called.map_err(told)?;
    let status = answer.status();
    let refused = FetchError::Refused(status.as_u16());
    status.is_success().then_some(answer).ok_or(refused)
}

fn told(error: ureq::Error) -> FetchError {
    match error {
        ureq::Error::Timeout(_) => FetchError::Timeout,
        ureq::Error::StatusCode(code) => FetchError::Refused(code),
        other => FetchError::Unreachable(other.to_string()),
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use desilt_core::base::Base;

    use super::{Limits, Source};

    /// A server for one request: it answers with `answer` and tells what it was asked.
    pub(crate) fn serve(answer: Vec<u8>) -> (String, JoinHandle<String>) {
        serve_with(move |_| answer)
    }

    /// A server for one request whose answer depends on what it was asked.
    pub(crate) fn serve_with(
        answer: impl FnOnce(&str) -> Vec<u8> + Send + 'static,
    ) -> (String, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/Winapp2.ini", listener.local_addr().unwrap());
        let serving = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut asked = Vec::new();
            while !asked.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                asked.push(byte[0]);
            }
            let asked = String::from_utf8(asked).unwrap();
            // A reader that has enough hangs up, which is not this server's trouble.
            stream.write_all(&answer(&asked)).ok();
            asked
        });
        (url, serving)
    }

    pub(crate) fn answer(status: &str, body: &[u8]) -> Vec<u8> {
        let length = body.len();
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\n\r\n");
        [head.as_bytes(), body].concat()
    }

    /// Without TLS and without a proxy, which a test on this machine has no use for.
    pub(crate) fn source(url: &str, largest: u64) -> Source {
        impatient(url, largest, Duration::from_secs(30))
    }

    pub(crate) fn impatient(url: &str, largest: u64, patience: Duration) -> Source {
        let limits = Limits {
            https_only: false,
            proxy: None,
            largest,
            patience,
        };
        Source::at(Base::Winapp2, url, limits)
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::time::Instant;

    use super::testing::{answer, impatient, serve, serve_with, source};
    use super::*;

    #[test]
    fn server_that_takes_the_request_and_says_nothing_is_given_up_on() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/Winapp2.ini", listener.local_addr().unwrap());
        let patience = Duration::from_millis(150);
        for request in [Source::opening, Source::whole] {
            let source = impatient(&url, LARGEST, patience);
            let begun = Instant::now();
            let result = request(&source);
            let waited = begun.elapsed();

            assert_eq!(result, Err(FetchError::Timeout));
            // Socket timeouts can round down to the system timer tick.
            assert!(
                (patience.saturating_sub(Duration::from_millis(20))..Duration::from_secs(5))
                    .contains(&waited),
                "{waited:?}"
            );
        }
        drop(listener);
    }

    #[test]
    fn opening_asks_for_the_first_bytes_and_reads_no_more_whatever_comes() {
        let base = [b"; Version: 260915\r\n".as_slice(), &[b'x'; 5000]].concat();
        let (url, serving) = serve(answer("200 OK", &base));

        let opening = source(&url, LARGEST).opening().unwrap();
        let asked = serving.join().unwrap().to_ascii_lowercase();

        assert_eq!(opening, base[..256]);
        assert!(asked.contains("range: bytes=0-255\r\n"), "{asked}");
        assert!(asked.contains("user-agent: desilt\r\n"), "{asked}");
        assert!(
            asked.starts_with("get /winapp2.ini http/1.1\r\n"),
            "{asked}"
        );
    }

    #[test]
    fn opening_is_asked_for_uncompressed_as_a_cut_compressed_one_cannot_be_read() {
        let base = [b"; Version: 260915\r\n".as_slice(), &[b'x'; 5000]].concat();
        let range = "206 Partial Content\r\nContent-Range: bytes 0-255/5019";
        let plain = answer(range, &base[..256]);
        // As GitHub does: the first 256 of the compressed bytes, a stored block of 1000 cut at 241.
        let gzip = [
            0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff, 1, 0xe8, 0x03, 0x17, 0xfc,
        ];
        let compressed = [gzip.as_slice(), &base[..241]].concat();
        let gzipped =
            "206 Partial Content\r\nContent-Range: bytes 0-255/*\r\nContent-Encoding: gzip";
        let compressed = answer(gzipped, &compressed);
        let (url, serving) = serve_with(move |asked| {
            let takes_gzip = asked.to_ascii_lowercase().contains("gzip");
            vec![plain, compressed].swap_remove(usize::from(takes_gzip))
        });

        let read = source(&url, LARGEST).opening();
        let asked = serving.join().unwrap().to_ascii_lowercase();

        assert_eq!(read, Ok(base[..256].to_vec()));
        assert!(asked.contains("accept-encoding: identity\r\n"), "{asked}");
    }

    #[test]
    fn whole_reads_all_of_a_rule_base_and_refuses_one_that_is_too_large() {
        let base = vec![b'x'; 1000];
        let (fitting, served) = serve(answer("200 OK", &base));
        let (too_large, also_served) = serve(answer("200 OK", &base));

        let whole = source(&fitting, 1000).whole();
        let refused = source(&too_large, 999).whole();

        assert_eq!(whole, Ok(base));
        assert_eq!(refused, Err(FetchError::TooLarge(999)));
        let said = refused.unwrap_err().to_string();
        assert_eq!(said, "the rule base is larger than 999 bytes");
        assert!(!served.join().unwrap().contains("Range"));
        also_served.join().unwrap();
    }

    #[test]
    fn answer_that_is_no_rule_base_is_told_and_a_redirect_is_not_followed() {
        let (missing, served) = serve(answer("404 Not Found", b"nothing here"));
        let elsewhere = "302 Found\r\nLocation: http://127.0.0.1:9/other";
        let (moved, also_served) = serve(answer(elsewhere, b""));
        let (silent, hung_up) = serve(Vec::new());

        let refused = source(&missing, LARGEST).whole();
        let redirected = source(&moved, LARGEST).opening();
        let unanswered = source(&silent, LARGEST).whole().unwrap_err();

        assert_eq!(refused, Err(FetchError::Refused(404)));
        let said = refused.unwrap_err().to_string();
        assert_eq!(said, "the server of the rule base answered 404");
        assert_eq!(redirected, Err(FetchError::Refused(302)));
        let said = unanswered.to_string();
        assert!(said.starts_with("cannot reach the rule base: "), "{said}");
        for server in [served, also_served, hung_up] {
            server.join().unwrap();
        }
    }

    #[test]
    fn rule_base_that_breaks_off_while_it_is_read_is_told_as_out_of_reach() {
        let head = "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n; Ver";
        let (opening_of, served) = serve(head.into());
        let (whole_of, also_served) = serve(head.into());

        let opening = source(&opening_of, LARGEST).opening();
        let whole = source(&whole_of, LARGEST).whole();

        assert!(
            matches!(opening, Err(FetchError::Unreachable(_))),
            "{opening:?}"
        );
        assert!(
            matches!(whole, Err(FetchError::Unreachable(_))),
            "{whole:?}"
        );
        served.join().unwrap();
        also_served.join().unwrap();
    }

    #[test]
    fn official_source_is_the_repository_and_takes_no_address_without_tls() {
        let published = [Base::Winapp2, Base::Winapp3];
        let official = published.map(|base| Source::official(base).unwrap());
        let limits = Limits {
            https_only: true,
            proxy: None,
            largest: LARGEST,
            patience: PATIENCE,
        };
        let plain = Source::at(Base::Winapp3, "http://127.0.0.1:9/Winapp2.ini", limits);

        let refused = plain.opening().unwrap_err().to_string();

        let urls = official.each_ref().map(|source| source.url.as_str());
        let expected = [
            "https://raw.githubusercontent.com/MoscaDotTo/Winapp2/master/Winapp2.ini",
            "https://raw.githubusercontent.com/MoscaDotTo/Winapp2/master/Winapp3/Winapp3.ini",
        ];
        assert_eq!(urls, expected);
        assert_eq!(official.each_ref().map(Source::base), published);
        assert!(Source::official(Base::Developer).is_none());
        #[cfg(unix)]
        for base in [Base::System, Base::Applications] {
            assert!(Source::official(base).is_none());
            assert_eq!(page(base), None);
            assert!(!Source::can_update(base));
        }
        let pages = [
            "https://github.com/MoscaDotTo/Winapp2",
            "https://github.com/MoscaDotTo/Winapp2/tree/master/Winapp3",
            "https://github.com/Solganis/Desilt/blob/main/rules/README.md#developer-tools",
        ];
        assert_eq!(Base::ALL.map(page), pages.map(Some));
        assert_eq!(Base::ALL.map(Source::can_update), [true, true, false]);
        assert_eq!(
            (official[0].largest, plain.base()),
            (8 * 1024 * 1024, Base::Winapp3)
        );
        assert!(refused.contains("https"), "{refused}");
    }
}
