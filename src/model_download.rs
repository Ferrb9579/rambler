use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE};

use rambler::models::ASR_MODEL_NAME;

/// Shown before a download starts.
pub(crate) const DOWNLOAD_SIZE: &str = "2.4 GB";
const DOWNLOAD_ATTEMPTS: u32 = 5;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

const QWEN_REPOSITORY: &str = "Qwen/Qwen3-ASR-0.6B";
const CLEANER_GGUF_REPOSITORY: &str = "superwhisper/s1-mini-GGUF";
const CLEANER_REPOSITORY: &str = "superwhisper/s1-mini";

const QWEN_FILES: &[&str] = &[
    "config.json",
    "generation_config.json",
    "merges.txt",
    "model.safetensors",
    "preprocessor_config.json",
    "tokenizer_config.json",
    "vocab.json",
];

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModelStatus {
    pub(crate) installed_files: usize,
    pub(crate) total_files: usize,
}

impl Default for ModelStatus {
    fn default() -> Self {
        Self {
            installed_files: 0,
            total_files: 9,
        }
    }
}

impl ModelStatus {
    pub(crate) fn installed(&self) -> bool {
        self.installed_files == self.total_files
    }
}

#[derive(Debug)]
pub(crate) enum DownloadEvent {
    /// Bytes so far and in total. The total is 0 if the server did not say.
    Progress {
        done: u64,
        total: u64,
    },
    Complete,
    Error(String),
}

struct DownloadFile {
    repository: &'static str,
    source_name: &'static str,
    destination: PathBuf,
}

pub(crate) fn status() -> Result<ModelStatus> {
    let files = manifest()?;
    let installed_files = files
        .iter()
        .filter(|file| valid_file(&file.destination))
        .count();
    Ok(ModelStatus {
        installed_files,
        total_files: files.len(),
    })
}

pub(crate) fn start() -> Receiver<DownloadEvent> {
    let (events, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("model-download".to_string())
        .spawn(move || {
            if let Err(error) = download_missing(&events) {
                let _ = events.send(DownloadEvent::Error(format!("{error:#}")));
            }
        })
        .expect("failed to start model downloader");
    receiver
}

fn manifest() -> Result<Vec<DownloadFile>> {
    if ASR_MODEL_NAME != "qwen3-asr-0.6b" {
        bail!("No download manifest is defined for {ASR_MODEL_NAME}");
    }

    let assets = rambler::models::assets_dir()?;
    let asr_directory = assets.join(ASR_MODEL_NAME);
    let mut files = QWEN_FILES
        .iter()
        .map(|name| DownloadFile {
            repository: QWEN_REPOSITORY,
            source_name: name,
            destination: asr_directory.join(name),
        })
        .collect::<Vec<_>>();
    files.push(DownloadFile {
        repository: CLEANER_GGUF_REPOSITORY,
        source_name: "s1-mini-q4_k_m.gguf",
        destination: assets.join("s1-mini-q4_k_m.gguf"),
    });
    files.push(DownloadFile {
        repository: CLEANER_REPOSITORY,
        source_name: "tokenizer.json",
        destination: assets.join("s1-mini-tokenizer.json"),
    });
    Ok(files)
}

fn download_missing(events: &mpsc::Sender<DownloadEvent>) -> Result<()> {
    let files = manifest()?;
    let client = Client::builder()
        .user_agent(format!("rambler/{}", env!("CARGO_PKG_VERSION")))
        .build()?;

    let missing: Vec<_> = files
        .iter()
        .filter(|file| !valid_file(&file.destination))
        .map(|file| {
            let url = format!(
                "https://huggingface.co/{}/resolve/main/{}",
                file.repository, file.source_name
            );
            (file, url)
        })
        .collect();
    let total = missing
        .iter()
        .map(|(_, url)| remote_size(&client, url))
        .sum::<Option<u64>>()
        .unwrap_or(0);

    let mut finished = 0;
    let mut reported = Instant::now();
    for (file, url) in &missing {
        if let Some(parent) = file.destination.parent() {
            fs::create_dir_all(parent)?;
        }
        download(&client, url, &file.destination, &mut |received| {
            if reported.elapsed() >= PROGRESS_INTERVAL {
                reported = Instant::now();
                let _ = events.send(DownloadEvent::Progress {
                    done: finished + received,
                    total,
                });
            }
        })
        .with_context(|| format!("could not download {}", file.source_name))?;
        finished += file.destination.metadata()?.len();
    }

    let _ = events.send(DownloadEvent::Complete);
    Ok(())
}

fn remote_size(client: &Client, url: &str) -> Option<u64> {
    let response = client.head(url).send().ok()?.error_for_status().ok()?;
    let length = response.headers().get(CONTENT_LENGTH)?;
    length.to_str().ok()?.parse().ok()
}

/// Downloads to a temporary file and renames it once complete. An interrupted
/// transfer continues where it stopped, also after a restart.
///
/// `progress` receives the number of bytes of this file that are on disk.
fn download(
    client: &Client,
    url: &str,
    destination: &Path,
    progress: &mut impl FnMut(u64),
) -> Result<()> {
    let mut name = destination.file_name().unwrap_or_default().to_owned();
    name.push(".rambler-download");
    let temporary = destination.with_file_name(name);

    let mut attempt = 1;
    loop {
        match download_rest(client, url, &temporary, progress) {
            Ok(()) => break,
            Err(error) if attempt < DOWNLOAD_ATTEMPTS && is_transient(&error) => {
                eprintln!("download attempt {attempt} failed, retrying: {error:#}");
                std::thread::sleep(Duration::from_secs(1 << attempt));
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
    fs::rename(&temporary, destination)?;
    Ok(())
}

fn download_rest(
    client: &Client,
    url: &str,
    temporary: &Path,
    progress: &mut impl FnMut(u64),
) -> Result<()> {
    let existing = temporary.metadata().map_or(0, |metadata| metadata.len());
    let mut request = client.get(url);
    if existing > 0 {
        request = request.header(RANGE, format!("bytes={existing}-"));
    }
    let response = request.send()?;

    if existing > 0 && response.status() == StatusCode::RANGE_NOT_SATISFIABLE {
        // Either every byte already arrived, or the file changed upstream.
        if total_length(&response) == Some(existing) {
            return Ok(());
        }
        fs::remove_file(temporary)?;
        return download_rest(client, url, temporary, progress);
    }
    let mut response = response.error_for_status()?;
    let resumed = response.status() == StatusCode::PARTIAL_CONTENT;
    let (offset, expected) = if resumed {
        (existing, total_length(&response))
    } else {
        (0, response.content_length())
    };
    let mut output = if resumed {
        File::options().append(true).open(temporary)?
    } else {
        File::create(temporary)?
    };
    let received = copy(&mut response, &mut output, |received| {
        progress(offset + received)
    })?;
    output.sync_all()?;
    if let Some(expected) = expected
        && offset + received != expected
    {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!("received {} of {expected} bytes", offset + received),
        )
        .into());
    }
    Ok(())
}

/// `io::copy`, but with a buffer suited to files of several gigabytes.
fn copy(
    input: &mut impl Read,
    output: &mut impl Write,
    mut progress: impl FnMut(u64),
) -> io::Result<u64> {
    let mut buffer = vec![0; 1 << 20];
    let mut total = 0;
    loop {
        match input.read(&mut buffer) {
            Ok(0) => return Ok(total),
            Ok(count) => {
                output.write_all(&buffer[..count])?;
                total += count as u64;
                progress(total);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// The complete size from `Content-Range: bytes 5-9/10` or `bytes */10`.
fn total_length(response: &Response) -> Option<u64> {
    let range = response.headers().get(CONTENT_RANGE)?.to_str().ok()?;
    range.rsplit_once('/')?.1.parse().ok()
}

/// Network trouble and busy servers are worth retrying. A missing file or a
/// full disk is not.
fn is_transient(error: &anyhow::Error) -> bool {
    if let Some(error) = error.downcast_ref::<reqwest::Error>() {
        return error.status().is_none_or(|status| {
            status.is_server_error()
                || status == StatusCode::TOO_MANY_REQUESTS
                || status == StatusCode::REQUEST_TIMEOUT
        });
    }
    error.downcast_ref::<io::Error>().is_some_and(|error| {
        // reqwest reports a failed body read as `Other`.
        matches!(
            error.kind(),
            io::ErrorKind::UnexpectedEof
                | io::ErrorKind::TimedOut
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::Other
        )
    })
}

fn valid_file(path: &Path) -> bool {
    path.metadata().is_ok_and(|metadata| metadata.len() > 0)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    use super::*;

    const BODY: &[u8] = b"0123456789";

    /// Serves `BODY`, honoring ranges, but drops the first connection halfway.
    fn flaky_server() -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut ranges = Vec::new();
            for connection in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut start = 0;
                let mut range = String::new();
                for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                    let line = line.unwrap().to_ascii_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(value) = line.strip_prefix("range: bytes=") {
                        range = value.to_owned();
                        start = value.trim_end_matches('-').parse().unwrap();
                    }
                }
                ranges.push(range);
                let status = if start == 0 {
                    "200 OK".to_owned()
                } else {
                    format!("206 Partial Content\r\nContent-Range: bytes {start}-9/10")
                };
                let length = BODY.len() - start;
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                let end = if connection == 0 { 4 } else { BODY.len() };
                stream.write_all(&BODY[start..end]).unwrap();
            }
            ranges
        });
        (url, server)
    }

    #[test]
    fn interrupted_download_resumes_where_it_stopped() {
        let directory =
            std::env::temp_dir().join(format!("rambler-download-test-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let destination = directory.join("model.bin");
        let (url, server) = flaky_server();
        let client = Client::builder().no_proxy().build().unwrap();

        let mut progress = Vec::new();
        download(&client, &url, &destination, &mut |bytes| {
            progress.push(bytes)
        })
        .unwrap();

        assert_eq!(fs::read(&destination).unwrap(), BODY);
        assert_eq!(server.join().unwrap(), ["", "4-"]);
        assert!(progress.is_sorted());
        assert_eq!(progress.last(), Some(&(BODY.len() as u64)));
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    #[ignore = "downloads about 2.4 GB of model files into assets/models"]
    fn downloads_the_real_models() {
        match start().into_iter().last() {
            Some(DownloadEvent::Complete) => assert!(status().unwrap().installed()),
            other => panic!("download did not complete: {other:?}"),
        }
    }

    #[test]
    fn current_model_has_a_complete_download_manifest() {
        let manifest = manifest().unwrap();
        assert_eq!(manifest.len(), 9);
        assert!(
            manifest
                .iter()
                .any(|file| file.source_name == "model.safetensors")
        );
        assert!(
            manifest
                .iter()
                .any(|file| file.source_name == "s1-mini-q4_k_m.gguf")
        );
    }
}
