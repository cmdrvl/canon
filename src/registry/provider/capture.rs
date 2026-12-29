//! A capture owns a request until it publishes its receipt. Different
//! requests share the source clock, including a server-directed cooldown.
use crate::distribution::cache::{ContentCache, sha256_digest};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{
    error::Error,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Limits {
    pub max_pages: usize,
    pub max_bytes: u64,
    pub max_calls: u32,
    pub deadline_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Page {
    pub start: Option<String>,
    pub queried_utc: String,
    pub response_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub revalidated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Progress {
    request_sha256: String,
    limits: Limits,
    expires_ms: i64,
    calls: u32,
    bytes: u64,
    validator: Option<String>,
    pages: Vec<Page>,
}

// A crashed process releases its OS lock. A partial final write cannot
// become a completed page.
fn lock(path: &Path, until: Instant) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(std::fs::TryLockError::WouldBlock) => return Err("capture lock deadline".into()),
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

pub(super) fn write_state(path: &Path, bytes: &[u8]) -> Result<()> {
    let stage = path.with_extension("pending");
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&stage)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(stage, path)?;
    Ok(())
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn retry_after(value: &str, now: i64) -> Option<u64> {
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(seconds.saturating_mul(1000));
    }
    DateTime::parse_from_rfc2822(value)
        .ok()
        .map(|end| end.timestamp_millis().saturating_sub(now).max(0) as u64)
}

struct SourceClock {
    path: PathBuf,
    delay_ms: u64,
    now: fn() -> i64,
    sleep: fn(Duration),
}

impl SourceClock {
    fn next(&self, deadline: i64) -> Result<File> {
        let now = (self.now)();
        let remaining = deadline.saturating_sub(now);
        if remaining <= 0 {
            return Err("capture deadline".into());
        }
        let guard = lock(
            &self.path.with_extension("lock"),
            Instant::now() + Duration::from_millis(remaining as u64),
        )?;
        let until = match fs::read_to_string(&self.path) {
            Ok(value) => value
                .parse::<i64>()
                .map_err(|_| "invalid shared source clock")?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error.into()),
        };
        if until >= deadline {
            return Err("source cooldown exceeds deadline".into());
        }
        let wait = until.saturating_sub((self.now)());
        if wait > 0 {
            (self.sleep)(Duration::from_millis(wait as u64));
        }
        if (self.now)() >= deadline {
            return Err("capture deadline".into());
        }
        self.pause(self.delay_ms)?;
        Ok(guard)
    }

    fn pause(&self, delay: u64) -> Result<()> {
        let next = (self.now)()
            .saturating_add(i64::try_from(delay.max(self.delay_ms)).unwrap_or(i64::MAX));
        write_state(&self.path, next.to_string().as_bytes())
    }
}

pub(super) struct Capture<'a> {
    cache: &'a ContentCache,
    checkpoint: PathBuf,
    progress: Progress,
    clock: SourceClock,
    _lock: File,
}

impl<'a> Capture<'a> {
    pub fn begin(
        cache: &'a ContentCache,
        digest: &str,
        source: &str,
        limits: Limits,
        delay_ms: u64,
    ) -> Result<Self> {
        Self::open(cache, digest, source, limits, delay_ms, None)
    }

    // A batch can contain several independent resources. Each resource has
    // one validator chain, while the budget and source clock span the batch.
    fn open(
        cache: &'a ContentCache,
        digest: &str,
        source: &str,
        limits: Limits,
        delay_ms: u64,
        shared_clock: Option<&Path>,
    ) -> Result<Self> {
        if limits.max_pages == 0
            || limits.max_calls == 0
            || limits.max_bytes == 0
            || !(1..=3_600_000).contains(&limits.deadline_ms)
        {
            return Err("invalid capture limits".into());
        }
        let root = cache.root().join("provider-capture");
        fs::create_dir_all(&root)?;
        let key = sha256_digest(digest.as_bytes());
        let checkpoint = root.join(&key[7..]).with_extension("checkpoint");
        let deadline = Duration::from_millis(limits.deadline_ms);
        let expires_ms = now_ms() + limits.deadline_ms as i64;
        let guard = lock(
            &checkpoint.with_extension("lock"),
            Instant::now() + deadline,
        )?;
        let progress = match fs::read(&checkpoint) {
            Ok(bytes) => {
                let state: Progress =
                    serde_json::from_slice(&bytes).map_err(|_| "invalid capture checkpoint")?;
                if state.request_sha256 != digest
                    || state.limits != limits
                    || state.pages.len() > limits.max_pages
                    || state.calls > limits.max_calls
                    || state.bytes > limits.max_bytes
                    || state.calls < state.pages.len() as u32
                    || shared_clock.is_none()
                        && state
                            .pages
                            .iter()
                            .any(|page| page.validator != state.validator)
                    || state
                        .pages
                        .iter()
                        .try_fold(0_u64, |sum, page| {
                            sum.checked_add(page.response_bytes.unwrap_or_default())
                        })
                        .is_none_or(|sum| sum > state.bytes)
                {
                    return Err("capture checkpoint mismatch".into());
                }
                state
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Progress {
                request_sha256: digest.to_owned(),
                limits,
                expires_ms,
                bytes: 0,
                calls: 0,
                validator: None,
                pages: Vec::new(),
            },
            Err(error) => return Err(error.into()),
        };
        let source_id = sha256_digest(source.as_bytes());
        let clocks = shared_clock.map_or(root, |path| path.join("provider-capture"));
        fs::create_dir_all(&clocks)?;
        let clock = SourceClock {
            path: clocks.join(&source_id[7..]).with_extension("clock"),
            delay_ms,
            now: now_ms,
            sleep: std::thread::sleep,
        };
        Ok(Self {
            cache,
            checkpoint,
            progress,
            clock,
            _lock: guard,
        })
    }

    pub fn pages(&self) -> &[Page] {
        &self.progress.pages
    }

    pub fn totals(&self) -> (u32, u64) {
        (self.progress.calls, self.progress.bytes)
    }

    fn save(&self) -> Result<()> {
        write_state(&self.checkpoint, &serde_json::to_vec(&self.progress)?)
    }

    pub fn read(
        &mut self,
        send: impl Fn(Duration) -> std::result::Result<ureq::Response, Box<ureq::Error>>,
        page_cap: u64,
        credential: Option<&str>,
    ) -> Result<Vec<u8>> {
        self.read_resource(
            send,
            page_cap,
            credential,
            !self.progress.pages.is_empty(),
            None,
        )?
        .ok_or_else(|| "unexpected HTTP 304".into())
    }

    fn read_resource(
        &mut self,
        send: impl Fn(Duration) -> std::result::Result<ureq::Response, Box<ureq::Error>>,
        page_cap: u64,
        credential: Option<&str>,
        continuation: bool,
        revalidate: Option<&str>,
    ) -> Result<Option<Vec<u8>>> {
        for attempt in 0..3 {
            if self.progress.calls >= self.progress.limits.max_calls
                || self.progress.pages.len() >= self.progress.limits.max_pages
            {
                return Err("capture call or page limit".into());
            }
            let remaining = self
                .progress
                .limits
                .max_bytes
                .saturating_sub(self.progress.bytes);
            if remaining == 0 {
                return Err("capture byte limit".into());
            }
            let guard = self.clock.next(self.progress.expires_ms)?;
            self.progress.calls += 1;
            self.save()?;
            let time = self.progress.expires_ms.saturating_sub((self.clock.now)());
            if time <= 0 {
                return Err("capture deadline".into());
            }
            let response = match send(Duration::from_millis(time as u64)) {
                Ok(response) => response,
                Err(error) => match *error {
                    ureq::Error::Status(_, response) => response,
                    ureq::Error::Transport(_) if attempt < 2 => continue,
                    ureq::Error::Transport(_) => return Err("capture transport failed".into()),
                },
            };
            let code = response.status();
            let retryable = matches!(code, 429 | 500 | 502 | 503 | 504);
            if retryable {
                let delay = response
                    .header("Retry-After")
                    .and_then(|value| retry_after(value, (self.clock.now)()))
                    .unwrap_or_else(|| self.clock.delay_ms.saturating_mul(1 << attempt));
                self.clock.pause(delay)?;
            }
            drop(guard);
            let validator = response.header("ETag").map(str::to_owned);
            if code == 304 {
                let prior = revalidate.ok_or("unexpected HTTP 304")?;
                if validator.as_deref().is_some_and(|tag| tag != prior)
                    || (self.clock.now)() > self.progress.expires_ms
                {
                    return Err("invalid conditional capture response".into());
                }
                self.progress.validator = Some(prior.to_owned());
                return Ok(None);
            }
            let declared = if response.header("Transfer-Encoding").is_none()
                && response.header("Content-Encoding").is_none()
            {
                response
                    .header("Content-Length")
                    .map(|value| value.parse::<u64>())
                    .transpose()?
            } else {
                None
            };
            let cap = page_cap.min(remaining);
            let bytes = self.body(response.into_reader(), cap)?;
            if declared.is_some_and(|length| length != bytes.len() as u64) {
                return Err("incomplete capture transfer".into());
            }
            if (self.clock.now)() > self.progress.expires_ms {
                return Err("capture deadline".into());
            }
            if retryable && attempt < 2 {
                continue;
            }
            if code != 200 {
                return Err(format!("capture HTTP status {code}").into());
            }
            if let Some(value) = &validator {
                ensure_no_credential(value.as_bytes(), credential)?;
            }
            if continuation && self.progress.validator != validator {
                return Err("capture validator changed".into());
            }
            self.progress.validator = validator;
            return Ok(Some(bytes));
        }
        Err("capture retry limit".into())
    }

    /// Reserve the next read before touching the body. If the process dies
    /// mid-read, the reservation stays charged. The first byte beyond the
    /// cap is a probe and never becomes part of an admitted page.
    fn body(&mut self, mut reader: impl Read, cap: u64) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut chunk = [0; 64 * 1024];
        loop {
            if (self.clock.now)() >= self.progress.expires_ms {
                return Err("capture deadline".into());
            }
            let available = cap - bytes.len() as u64;
            let amount = available.saturating_add(1).min(chunk.len() as u64) as usize;
            let before = self.progress.bytes;
            self.progress.bytes += amount as u64;
            self.save()?;
            let count = reader
                .read(&mut chunk[..amount])
                .map_err(|_| "incomplete capture transfer")?;
            self.progress.bytes = before + count as u64;
            self.save()?;
            if count == 0 {
                return Ok(bytes);
            }
            if count as u64 > available {
                return Err("capture byte limit".into());
            }
            bytes.extend_from_slice(&chunk[..count]);
        }
    }

    pub fn accept(&mut self, start: Option<String>, bytes: &[u8]) -> Result<()> {
        self.accept_page(start, bytes, false)
    }

    fn accept_page(
        &mut self,
        start: Option<String>,
        bytes: &[u8],
        revalidated: bool,
    ) -> Result<()> {
        let response_sha256 = sha256_digest(bytes);
        self.cache.put_blob(&response_sha256, bytes)?;
        self.progress.pages.push(Page {
            start,
            queried_utc: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            response_sha256,
            validator: self.progress.validator.clone(),
            response_bytes: Some(if revalidated { 0 } else { bytes.len() as u64 }),
            revalidated,
        });
        self.save()
    }
}

/// GET batches store their source bytes beside the offline snapshot. Replay
/// walks the same request sequence and checks each URL before opening a blob.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GetReceipt {
    pub request_sha256: String,
    pub pages: Vec<Page>,
    pub calls: u32,
    pub bytes: u64,
}

pub(super) struct Get<'a> {
    cache: &'a ContentCache,
    live: Option<Capture<'a>>,
    receipt: GetReceipt,
    index: usize,
    revalidated: bool,
}

impl<'a> Get<'a> {
    pub fn begin(
        cache: &'a ContentCache,
        base: &Path,
        digest: &str,
        source: &str,
        limits: Limits,
        delay: u64,
    ) -> Result<Self> {
        let live = Capture::open(cache, digest, source, limits, delay, Some(base))?;
        let (calls, bytes) = live.totals();
        let receipt = GetReceipt {
            request_sha256: digest.to_owned(),
            pages: live.pages().to_vec(),
            calls,
            bytes,
        };
        Ok(Self {
            cache,
            live: Some(live),
            receipt,
            index: 0,
            revalidated: false,
        })
    }

    pub fn replay(
        cache: &'a ContentCache,
        receipt: &GetReceipt,
        digest: &str,
        limits: &Limits,
    ) -> Result<Self> {
        if receipt.request_sha256 != digest
            || receipt.calls > limits.max_calls
            || receipt.bytes > limits.max_bytes
            || receipt.pages.len() > limits.max_pages
            || receipt.pages.len() > receipt.calls as usize
            || receipt
                .pages
                .iter()
                .try_fold(0u64, |n, p| n.checked_add(p.response_bytes?))
                .is_none_or(|n| n > receipt.bytes)
        {
            return Err("invalid GET receipt".into());
        }
        Ok(Self {
            cache,
            live: None,
            receipt: receipt.clone(),
            index: 0,
            revalidated: false,
        })
    }

    pub fn page(
        &mut self,
        url: &url::Url,
        continuation: bool,
        cap: u64,
        agent: Option<&str>,
    ) -> Result<Vec<u8>> {
        self.fetch(url, continuation, cap, agent, None)
    }

    pub fn directory(
        &mut self,
        url: &url::Url,
        cap: u64,
        agent: Option<&str>,
        prior: Option<(&Path, &Page)>,
    ) -> Result<Vec<u8>> {
        self.fetch(url, false, cap, agent, prior)
    }

    fn fetch(
        &mut self,
        url: &url::Url,
        continuation: bool,
        cap: u64,
        agent: Option<&str>,
        prior: Option<(&Path, &Page)>,
    ) -> Result<Vec<u8>> {
        let address = url.as_str();
        self.revalidated = false;
        if let Some(page) = self.receipt.pages.get(self.index) {
            if page.start.as_deref() != Some(address)
                || !page.response_sha256.starts_with("sha256:")
                || DateTime::parse_from_rfc3339(&page.queried_utc).is_err()
                || continuation
                    && (self.index == 0
                        || self.receipt.pages[self.index - 1].validator != page.validator)
            {
                return Err("invalid GET page chain".into());
            }
            let bytes = self
                .cache
                .get_blob(&page.response_sha256)?
                .ok_or("missing GET response")?;
            let length = if page.revalidated {
                0
            } else {
                bytes.len() as u64
            };
            if bytes.len() as u64 > cap
                || page.response_bytes != Some(length)
                || page.revalidated && (continuation || page.validator.is_none())
            {
                return Err("invalid GET response length".into());
            }
            return Ok(bytes);
        }
        let live = self.live.as_mut().ok_or("incomplete GET receipt")?;
        let previous = prior
            .filter(|(_, page)| page.start.as_deref() == Some(address) && page.validator.is_some());
        let tag = previous.and_then(|(_, page)| page.validator.as_deref());
        let bytes = live.read_resource(
            |timeout| {
                let client = ureq::AgentBuilder::new()
                    .redirects(0)
                    .timeout_connect(timeout.min(Duration::from_secs(10)))
                    .build();
                let mut request = client.get(address).timeout(timeout);
                if let Some(agent) = agent {
                    request = request.set("User-Agent", agent);
                }
                if let Some(etag) = tag {
                    request = request.set("If-None-Match", etag);
                }
                request.call().map_err(Box::new)
            },
            cap,
            agent,
            continuation,
            tag,
        )?;
        let Some(bytes) = bytes else {
            let (root, page) = previous.ok_or("missing prior index")?;
            let data = ContentCache::read_only(root)
                .get_blob(&page.response_sha256)?
                .ok_or("missing previous index")?;
            if data.len() as u64 > cap || data.is_empty() {
                return Err("invalid previous index".into());
            }
            self.revalidated = true;
            return Ok(data);
        };
        ensure_no_credential(&bytes, agent)?;
        Ok(bytes)
    }

    // Only validated responses may advance the resume cursor. The byte
    // and call reservations have already been charged, even on rejection.
    pub fn admit(&mut self, url: &url::Url, bytes: &[u8]) -> Result<&Page> {
        let i = self.index;
        self.index += 1;
        if let Some(page) = self.receipt.pages.get(i) {
            return Ok(page);
        }
        let live = self.live.as_mut().ok_or("missing GET page")?;
        live.accept_page(Some(url.as_str().to_owned()), bytes, self.revalidated)?;
        Ok(&live.pages()[i])
    }

    pub fn finish(&self) -> Result<GetReceipt> {
        let mut receipt = self.receipt.clone();
        if let Some(live) = &self.live {
            receipt.pages = live.pages().to_vec();
            (receipt.calls, receipt.bytes) = live.totals();
        }
        if self.index != receipt.pages.len() {
            return Err("unconsumed GET pages".into());
        }
        Ok(receipt)
    }
}

pub(super) fn ensure_no_credential(bytes: &[u8], credential: Option<&str>) -> Result<()> {
    if let Some(credential) = credential {
        fn contains(value: &serde_json::Value, needle: &str) -> bool {
            match value {
                serde_json::Value::String(s) => s.contains(needle),
                serde_json::Value::Array(items) => items.iter().any(|item| contains(item, needle)),
                serde_json::Value::Object(fields) => fields
                    .iter()
                    .any(|(key, item)| key.contains(needle) || contains(item, needle)),
                _ => false,
            }
        }
        let json = serde_json::to_string(credential)?;
        let escaped = &json.as_bytes()[1..json.len() - 1];
        if [credential.as_bytes(), escaped].iter().any(|needle| {
            !needle.is_empty() && bytes.windows(needle.len()).any(|window| window == *needle)
        }) || serde_json::from_slice::<serde_json::Value>(bytes)
            .is_ok_and(|value| contains(&value, credential))
        {
            return Err("capture refused to cache content containing a credential".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};

    #[test]
    fn short_transfer_and_interrupted_body_are_charged_on_resume() {
        struct Interrupted;
        impl Read for Interrupted {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("interrupted"))
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let cache = ContentCache::new(tmp.path());
        let limits = Limits {
            max_pages: 2,
            max_bytes: 26,
            max_calls: 4,
            deadline_ms: 10_000,
        };
        let begin = || Capture::begin(&cache, "cut", "source", limits.clone(), 1);
        let mut first = begin().unwrap();
        let response = |_: Duration| {
            Ok("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort"
                .parse()
                .unwrap())
        };
        assert!(first.read(response, 10, None).is_err());
        // An interrupted read cannot certify how many bytes arrived.
        assert_eq!(first.totals(), (1, 11));
        drop(first);
        let mut resumed = begin().unwrap();
        let cut = std::io::Cursor::new(b"abc").chain(Interrupted);
        assert!(resumed.body(cut, 10).is_err());
        drop(resumed);
        let mut last = begin().unwrap();
        assert_eq!(last.totals(), (1, 22));
        assert!(last.read(response, 10, None).is_err());
        assert_eq!(last.totals(), (2, 27));
        drop(last);
        assert!(begin().is_err());
    }

    #[test]
    fn escaped_credentials_in_nested_response_fields_are_rejected() {
        for bytes in [
            br#"{"next":"\u0073ecret"}"#.as_slice(),
            br#"{"data":[{"\u0073ecret":1}]}"#,
        ] {
            assert!(ensure_no_credential(bytes, Some("secret")).is_err());
        }
    }

    #[test]
    fn cooldown_is_shared_and_exhausted_deadline_sends_nothing() {
        static NOW: AtomicI64 = AtomicI64::new(1000);
        let tmp = tempfile::tempdir().unwrap();
        let cache = ContentCache::new(tmp.path());
        let limits = Limits {
            max_pages: 1,
            max_bytes: 100,
            max_calls: 3,
            deadline_ms: 10_000,
        };
        let worker = |request: &str| {
            let mut capture =
                Capture::begin(&cache, request, "source", limits.clone(), 100).unwrap();
            capture.clock.now = || NOW.load(Ordering::SeqCst);
            capture.clock.sleep = |duration| {
                NOW.fetch_add(duration.as_millis() as i64, Ordering::SeqCst);
            };
            capture.progress.expires_ms = 11_000;
            capture
        };
        let mut first = worker("one");
        let mut second = worker("two");
        let limited = |seconds: u32| {
            let response = format!(
                "HTTP/1.1 429 limited\r\nRetry-After: {seconds}\r\nContent-Length: 4\r\n\r\nwait"
            )
            .parse()
            .unwrap();
            Err(Box::new(ureq::Error::Status(429, response)))
        };
        let attempts = std::cell::Cell::new(0);
        let later = |_: Duration| {
            attempts.set(attempts.get() + 1);
            Ok(ureq::Response::new(200, "OK", "{}").unwrap())
        };
        first.progress.limits.max_calls = 1;
        assert!(first.read(|_| limited(2), 100, None).is_err());
        assert_eq!(first.totals(), (1, 4));
        assert_eq!(second.read(later, 100, None).unwrap(), b"{}");
        assert_eq!(NOW.load(Ordering::SeqCst), 3000);
        assert_eq!(attempts.get(), 1);
        assert!(second.read(|_| limited(60), 100, None).is_err());
        assert_eq!(second.totals(), (2, 6));
        let mut third = worker("three");
        assert!(third.read(later, 100, None).is_err());
        assert_eq!(third.totals(), (0, 0));
        assert_eq!(attempts.get(), 1);
        eprintln!("capture calls=3 bytes=10 shared_wait_ms=2000 long_cooldown_calls=0");
        assert_eq!(NOW.load(Ordering::SeqCst), 3100);
    }
}
