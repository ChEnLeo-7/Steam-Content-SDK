//! Temporary, opt-in Android playback probes. Never pass URLs, credentials, or errors here.

#[cfg(target_os = "android")]
mod android {
    use std::ffi::{c_char, c_int, CString};
    use std::sync::OnceLock;
    use std::time::Instant;

    const TAG: &[u8] = b"SCPlaybackDiag\0";
    const DEBUG: c_int = 3;
    #[link(name = "log")]
    extern "C" {
        fn __android_log_is_loggable(priority: c_int, tag: *const c_char, default: c_int) -> c_int;
        fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }
    pub(super) fn enabled() -> bool {
        // Static NUL-terminated tag; default WARN disables probes unless explicitly enabled.
        unsafe { __android_log_is_loggable(DEBUG, TAG.as_ptr().cast(), 5) != 0 }
    }
    pub(super) fn emit(event: &str, fields: std::fmt::Arguments<'_>) {
        static START: OnceLock<Instant> = OnceLock::new();
        let ts_us = START.get_or_init(Instant::now).elapsed().as_micros();
        if let Ok(text) = CString::new(format!("ts_us={ts_us} event={event} {fields}")) {
            // CString and static tag remain valid for the synchronous native log call.
            unsafe {
                __android_log_write(DEBUG, TAG.as_ptr().cast(), text.as_ptr());
            }
        }
    }
}

pub(crate) fn enabled() -> bool {
    #[cfg(target_os = "android")]
    {
        android::enabled()
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

pub(crate) fn emit(event: &str, fields: std::fmt::Arguments<'_>) {
    #[cfg(target_os = "android")]
    if enabled() {
        android::emit(event, fields);
    }
    #[cfg(not(target_os = "android"))]
    let _ = (event, fields);
}

static ACTIVE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PEAK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static COMPLETED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SAMPLING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Counts logical CDN source calls after pool admission (HTTP retries remain within a call).
pub(crate) struct FetchProbe(bool);
impl FetchProbe {
    pub(crate) fn start(chunk: &sc_types::ManifestChunk) -> Self {
        use std::sync::atomic::Ordering::Relaxed;
        let on = enabled();
        if on {
            let active = ACTIVE.fetch_add(1, Relaxed).saturating_add(1);
            PEAK.fetch_max(active, Relaxed);
            emit(
                "source_start",
                format_args!(
                    "chunk={} offset={} active={} peak={}",
                    chunk.id,
                    chunk.offset,
                    active,
                    PEAK.load(Relaxed)
                ),
            );
            if !SAMPLING.swap(true, std::sync::atomic::Ordering::AcqRel) {
                // Only diagnostic work: exits once no source call remains; no session ownership.
                let _ = std::thread::Builder::new()
                    .name("sc-playback-diag".into())
                    .spawn(|| {
                        loop {
                            std::thread::sleep(std::time::Duration::from_secs(1));
                            emit(
                                "source_sample",
                                format_args!(
                                    "active={} peak={} completed={}",
                                    ACTIVE.load(Relaxed),
                                    PEAK.load(Relaxed),
                                    COMPLETED.load(Relaxed)
                                ),
                            );
                            if ACTIVE.load(Relaxed) == 0 {
                                SAMPLING.store(false, std::sync::atomic::Ordering::Release);
                                // Close the race with a source admitted as the sampler was exiting.
                                if ACTIVE.load(Relaxed) == 0
                                    || SAMPLING.swap(true, std::sync::atomic::Ordering::AcqRel)
                                {
                                    break;
                                }
                            }
                        }
                    });
            }
        }
        Self(on)
    }
}
impl Drop for FetchProbe {
    fn drop(&mut self) {
        if self.0 {
            use std::sync::atomic::Ordering::Relaxed;
            ACTIVE.fetch_sub(1, Relaxed);
            COMPLETED.fetch_add(1, Relaxed);
        }
    }
}

/// Defense in depth: probes accept only a bounded bare DNS hostname, never URL syntax.
pub(crate) fn host(host: Option<&str>) -> &str {
    host.filter(|h| {
        !h.is_empty()
            && h.len() <= 253
            && h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    })
    .unwrap_or("none")
}

#[cfg(test)]
mod tests {
    #[test]
    fn diagnostic_host_rejects_secret_bearing_syntax() {
        assert_eq!(super::host(Some("cache.example.net")), "cache.example.net");
        for value in [
            "https://cache.example.net/path?token=secret",
            "user@host",
            "host:443",
            "host\nsecret",
        ] {
            assert_eq!(super::host(Some(value)), "none");
        }
    }
}
