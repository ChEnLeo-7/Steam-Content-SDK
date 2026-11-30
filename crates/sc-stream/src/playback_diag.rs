//! Temporary opt-in Android stream probes. Fields contain only chunk identity/timings.
#[cfg(target_os = "android")]
mod android {
    use std::ffi::{c_char, c_int, CString};
    const TAG: &[u8] = b"SCPlaybackDiag\0";
    #[link(name = "log")]
    extern "C" {
        fn __android_log_is_loggable(priority: c_int, tag: *const c_char, default: c_int) -> c_int;
        fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }
    pub(super) fn emit(event: &str, fields: std::fmt::Arguments<'_>) {
        // Static NUL-terminated tag; WARN default means explicit DEBUG property is required.
        if unsafe { __android_log_is_loggable(3, TAG.as_ptr().cast(), 5) } == 0 {
            return;
        }
        if let Ok(text) = CString::new(format!("event={event} {fields}")) {
            // Both pointers remain alive for the synchronous log call.
            unsafe {
                __android_log_write(3, TAG.as_ptr().cast(), text.as_ptr());
            }
        }
    }
}
pub(crate) fn emit(event: &str, fields: std::fmt::Arguments<'_>) {
    #[cfg(target_os = "android")]
    android::emit(event, fields);
    #[cfg(not(target_os = "android"))]
    let _ = (event, fields);
}
