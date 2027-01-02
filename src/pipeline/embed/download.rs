//! Downloading a model with the certificates of the system.
//!
//! fastembed downloads what its cache lacks with the blocking client of
//! `hf-hub`, which trusts Mozilla's certificates alone: neither those of the
//! system nor `SSL_CERT_FILE`, where knot leaves `KNOT_CUSTOM_CA_CERTS`. Behind a
//! proxy that inspects TLS it gets nothing. The asynchronous client of the same
//! crate trusts them and fills the same cache, where fastembed then finds every
//! file.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use fastembed::TextEmbedding;
use hf_hub::Cache;
use hf_hub::api::tokio::{Api, ApiBuilder, ApiError};

use super::EmbedModelChoice;

/// The files fastembed reads besides those of the model.
const TOKENIZER_FILES: [&str; 4] = [
    "tokenizer.json",
    "config.json",
    "special_tokens_map.json",
    "tokenizer_config.json",
];

/// How to have the system trust the CA of a proxy: OpenSSL reads the file that
/// knot is given, macOS and Windows only their own certificates.
const TO_TRUST_A_PROXY: &str = if cfg!(any(target_os = "macos", windows)) {
    "Behind a proxy that inspects TLS, add its CA to the certificates of the system"
} else {
    "Behind a proxy that inspects TLS, set KNOT_CUSTOM_CA_CERTS to a file with the certificate of its CA"
};

/// How long the download of another process may write nothing. It writes 10 MB at
/// a time.
const STALLED_AFTER: Duration = Duration::from_secs(300);

/// Whether `error` comes from a server whose certificate is not trusted: every
/// TLS library names it in its message.
pub(super) fn distrusts_certificate(error: &(dyn Error + 'static)) -> bool {
    let mut causes = std::iter::successors(Some(error), |&error| error.source());
    causes.any(|error| error.to_string().to_lowercase().contains("certificate"))
}

/// Downloads the files of `choice` that `cache_dir` lacks.
pub(super) fn fetch_with_system_certificates(
    choice: &EmbedModelChoice,
    cache_dir: &Path,
    show_progress: bool,
) -> Result<()> {
    let model = TextEmbedding::get_model_info(&choice.model)?;
    let files: Vec<&str> = std::iter::once(&model.model_file)
        .chain(&model.additional_files)
        .map(String::as_str)
        .chain(TOKENIZER_FILES)
        .collect();
    let fetch = || fetch(&hub(cache_dir, show_progress)?, &model.model_code, &files);
    // Models are loaded from asynchronous code too, whose threads cannot wait
    // for a runtime.
    let fetched = std::thread::scope(|scope| {
        let download = scope.spawn(|| retried(fetch, std::thread::sleep));
        download.join()
    });
    let fetched = fetched.map_err(|_| anyhow!("The download of the model panicked"))?;
    fetched.map_err(|error| {
        let failed = "Failed to download the embedding model";
        match distrusts_certificate(error.as_ref()) {
            true => error.context(format!("{failed}. {TO_TRUST_A_PROXY}")),
            false => error.context(failed),
        }
    })
}

/// `fetch`, tried again as fastembed does with its own client: after 1, 2 and 4
/// seconds when it fails in a way that may pass, and for as long as another
/// process is downloading the file. What was downloaded is kept.
fn retried(fetch: impl Fn() -> Result<()>, mut pause: impl FnMut(Duration)) -> Result<()> {
    let mut pauses = [1, 2, 4].map(Duration::from_secs).into_iter();
    loop {
        let Err(error) = fetch() else {
            return Ok(());
        };
        // The client waited five seconds for the other one.
        if is_downloaded_by_another(&error) {
            continue;
        }
        match pauses.next().filter(|_| may_pass(&error)) {
            Some(time) => pause(time),
            None => return Err(error),
        }
    }
}

/// Whether `error` is that another process holds the file, and writes to it.
fn is_downloaded_by_another(error: &anyhow::Error) -> bool {
    let Some(ApiError::LockAcquisition(lock)) = error.downcast_ref() else {
        return false;
    };
    let partial = std::fs::metadata(lock.with_extension("sync.part"));
    let written = partial.and_then(|file| file.modified());
    written.is_ok_and(|at| at.elapsed().is_ok_and(|ago| ago < STALLED_AFTER))
}

/// Whether another try may not fail with `error`: the server is busy, or the
/// connection was lost.
fn may_pass(error: &anyhow::Error) -> bool {
    match error.downcast_ref() {
        Some(ApiError::RequestError(error)) => match error.status() {
            Some(status) => status.as_u16() == 429 || status.is_server_error(),
            None => !distrusts_certificate(error),
        },
        Some(ApiError::LockAcquisition(_)) => true,
        _ => false,
    }
}

/// Downloads the `files` of `model` that the cache of `hub` lacks. Whatever a try
/// leaves running ends with its runtime.
fn fetch(hub: &Api, model: &str, files: &[&str]) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let repo = hub.model(model.to_string());
    runtime.block_on(async {
        for file in files {
            repo.get(file)
                .await
                .with_context(|| format!("Failed to download {}", repo.url(file)))?;
        }
        Ok(())
    })
}

/// A client with what fastembed gives its own.
fn hub(cache_dir: &Path, show_progress: bool) -> Result<Api> {
    let cache = variable("HF_HOME").map_or_else(|| cache_dir.to_path_buf(), PathBuf::from);
    let mut hub = ApiBuilder::from_cache(Cache::new(cache))
        .with_token(token())
        .with_progress(show_progress);
    if let Some(endpoint) = variable("HF_ENDPOINT").filter(|endpoint| !endpoint.is_empty()) {
        hub = hub.with_endpoint(endpoint.trim_end_matches('/').to_string());
    }
    Ok(hub.build()?)
}

/// The token of `HF_TOKEN`, else the one that `huggingface-cli login` left in
/// `HF_HOME` or in the home directory.
fn token() -> Option<String> {
    let given = variable("HF_TOKEN").map(|token| token.trim().to_string());
    given.filter(|token| !token.is_empty()).or_else(|| {
        let of_hub = variable("HF_HOME").filter(|home| !home.is_empty());
        let of_user = std::env::home_dir().map(|home| home.join(".cache/huggingface"));
        let mut homes = of_hub.map(PathBuf::from).into_iter().chain(of_user);
        homes.find_map(|home| Cache::new(home.join("hub")).token())
    })
}

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// An error whose cause is another one.
    #[derive(Debug)]
    struct Failed(Box<dyn Error>);

    impl std::fmt::Display for Failed {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "Failed to retrieve 'model.onnx'")
        }
    }

    impl Error for Failed {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(self.0.as_ref())
        }
    }

    /// The cause tells an untrusted certificate, whatever library reports it:
    /// rustls, OpenSSL, macOS or Windows.
    #[test]
    fn an_untrusted_certificate_is_told_from_the_causes() {
        for (cause, expected) in [
            ("invalid peer certificate: UnknownIssuer", true),
            (
                "error:0A000086:SSL routines::certificate verify failed",
                true,
            ),
            ("The certificate was not trusted.", true),
            (
                "A certificate chain processed, but terminated in a root",
                true,
            ),
            ("Peer disconnected", false),
            ("http status: 429", false),
        ] {
            let error = Failed(Box::new(Failed(cause.into())));
            assert_eq!(distrusts_certificate(&error), expected, "{cause}");
        }
    }

    /// A download from a server that gives the next of `answers` to each request,
    /// and closes the connection when there is none.
    fn download_from(answers: &[&str]) -> (Result<()>, Vec<u64>) {
        let server = TcpListener::bind("127.0.0.1:0").expect("a port");
        let endpoint = format!("http://{}", server.local_addr().expect("an address"));
        let answers: Vec<String> = answers.iter().map(|answer| answer.to_string()).collect();
        std::thread::spawn(move || {
            let mut answers = answers.into_iter();
            for client in server.incoming() {
                let mut client = client.expect("a client");
                let _ = client.read(&mut [0; 4096]);
                if let Some(answer) = answers.next() {
                    let head = "Connection: close\r\nETag: \"1\"\r\nX-Repo-Commit: 1";
                    let _ = write!(client, "HTTP/1.1 {answer}\r\n{head}\r\n\r\n");
                }
            }
        });
        let cache = tempfile::tempdir().expect("a directory");
        let hub = ApiBuilder::from_cache(Cache::new(cache.path().to_path_buf()));
        let hub = hub.with_endpoint(endpoint).with_progress(false).build();
        let hub = hub.expect("a client");
        let mut pauses = Vec::new();
        let fetched = retried(
            || fetch(&hub, "qa/model", &["config.json"]),
            |time| pauses.push(time.as_secs()),
        );
        (fetched, pauses)
    }

    /// Issue #319: as the other client, this one does not give up on the first
    /// connection that is lost.
    #[test]
    fn a_download_is_tried_again_when_it_may_work() {
        for (answers, expected) in [
            (&["503 Busy"; 9][..], &[1, 2, 4][..]),
            (&["429 Too many requests"; 9], &[1, 2, 4]),
            (&[], &[1, 2, 4]),
            (&["404 Not found"], &[]),
            (&["401 Unauthorized"], &[]),
            (&["502 Bad gateway", "404 Not found"], &[1]),
        ] {
            let (fetched, pauses) = download_from(answers);
            assert!(fetched.is_err(), "{answers:?}");
            assert_eq!(pauses, expected, "{answers:?}");
        }
    }

    /// The first run of two programs downloads the same model.
    #[test]
    fn a_download_waits_for_the_one_of_another_process() {
        let directory = tempfile::tempdir().expect("a directory");
        let lock = directory.path().join("blob.lock");
        let fetch_after = |locked: u32| {
            let tries = Cell::new(0);
            let mut pauses = Vec::new();
            let fetch = || {
                tries.set(tries.get() + 1);
                match tries.get() > locked {
                    true => Ok(()),
                    false => Err(ApiError::LockAcquisition(lock.clone()).into()),
                }
            };
            let fetched = retried(fetch, |time| pauses.push(time.as_secs()));
            (fetched.is_ok(), pauses)
        };
        // One that writes nothing may have ended, or be dead.
        assert_eq!(fetch_after(2), (true, vec![1, 2]));
        assert_eq!(fetch_after(9), (false, vec![1, 2, 4]));
        std::fs::write(directory.path().join("blob.sync.part"), "half").expect("a partial file");
        assert_eq!(fetch_after(9), (true, vec![]));
    }
}
