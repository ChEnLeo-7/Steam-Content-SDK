//! Host-facing manifest file listing: the range family's content-resolution companion (ADR 0030).
//!
//! One engine call resolves the content and lists the decoded manifest's files, and the handle that comes back
//! serves them one field at a time. A host never sees a Depot Key or an encrypted name; it sees the relative
//! path exactly as the manifest states it, which is also the path `sc_stream_open` accepts.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use sc_content::{list_manifest_files, ManifestFileSummary};

use crate::{catch_abi, engines, invalid_handle, lock, next_handle, set_error, ScStatus};

/// The ordinal space a file row's state uses.
///
/// The space is append-only from the first release that publishes it, and this release defines one reading: a
/// row exists exactly when its index is inside the list, so a host reads `PRESENT` for every row
/// [`sc_manifest_file_read`] answers with and gets [`ScStatus::InvalidArgument`] for an index outside it.
pub mod manifest_file_state {
    /// The manifest describes the file.
    pub const PRESENT: u32 = 0;
}

/// A versioned request for one decoded manifest's file list.
///
/// This is the first release of the struct, so the whole size is required: a caller either knows this family or
/// does not call it. It carries the same content identity a range stream takes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScManifestFilesRequest {
    pub struct_size: u32,
    pub reserved: u32,
    pub app_id: u64,
    pub depot_id: u64,
    pub manifest_id: u64,
}

/// One file of a decoded manifest, read by index.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScManifestFileRow {
    pub struct_size: u32,
    pub reserved: u32,
    /// A [`manifest_file_state`] value.
    pub state: u32,
    /// The manifest's own file flags, the directory bit included.
    pub flags: u32,
    /// The decoded file's size in bytes.
    pub size: u64,
    /// How many chunks the file is made of.
    pub chunk_count: u32,
    pub reserved2: u32,
}

/// One resolved manifest's files, held until the host retires the handle.
struct ManifestListEntry {
    files: Vec<ManifestFileSummary>,
    owner: u64,
}

/// The process-local handle table for manifest file lists.
type ManifestListRegistry = Mutex<HashMap<u64, ManifestListEntry>>;

static MANIFEST_LISTS: OnceLock<ManifestListRegistry> = OnceLock::new();

fn manifest_lists() -> &'static ManifestListRegistry {
    MANIFEST_LISTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Retires every list an engine produced. Called when the engine is released.
///
/// A list is a reading of one engine's resolver, so it cannot outlive that engine.
pub(crate) fn release_engine_manifest_lists(owner: u64) {
    if let Ok(mut registry) = lock(manifest_lists(), "manifest list") {
        registry.retain(|_, entry| entry.owner != owner);
    }
}

/// Resolves one content identity and lists the decoded manifest's files.
///
/// The same data plane the range family needs is what this reads through, so an engine without one reports
/// [`ScStatus::Unsupported`] instead of an empty list: "this engine cannot read a depot manifest" is a different
/// answer from "this manifest has no files".
///
/// # Safety
/// `request` must point to a readable [`ScManifestFilesRequest`] and `out_list` to writable storage for one
/// `u64` when it is non-null.
#[no_mangle]
pub unsafe extern "C" fn sc_manifest_files_open(
    engine: u64,
    request: *const ScManifestFilesRequest,
    out_list: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_list.is_null() {
            set_error("manifest list output is null");
            return ScStatus::InvalidArgument;
        }
        if request.is_null() {
            set_error("manifest files request is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(request.cast::<u32>()) };
        let full = std::mem::size_of::<ScManifestFilesRequest>() as u32;
        if declared < full {
            set_error("manifest files request struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        let values = unsafe { std::ptr::read_unaligned(request) };
        if values.app_id == 0 || values.depot_id == 0 {
            set_error("a manifest files request needs a non-zero app and depot");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
        };
        if engine_entry
            .closed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return ScStatus::Closed;
        }
        let Some(plane) = engine_entry.stream_plane.clone() else {
            set_error("this engine cannot read a depot manifest");
            return ScStatus::Unsupported;
        };
        let content = sc_content::ContentId::new(
            sc_types::AppId::new(values.app_id),
            sc_types::DepotId::new(values.depot_id),
            sc_types::ManifestId::new(values.manifest_id),
        );
        let runtime = match crate::session::runtime() {
            Ok(runtime) => runtime,
            Err(status) => return status,
        };
        // Resolving is network work, so it runs on the library runtime and the caller waits on a channel.
        let (sender, receiver) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let listed = list_manifest_files(
                plane.resolver.as_ref(),
                content,
                plane.trust_roots_pem.as_slice(),
            )
            .await;
            let _ = sender.send(listed);
        });
        let listed = match receiver.recv() {
            Ok(value) => value,
            Err(_) => {
                set_error("the manifest list task did not answer");
                return ScStatus::Internal;
            }
        };
        let files = match listed {
            Ok(files) => files,
            Err(error) => {
                set_error(error.to_string());
                return match error {
                    sc_content::ContentError::Sdk(inner)
                        if matches!(inner.code, sc_types::ErrorCode::InvalidInput) =>
                    {
                        ScStatus::InvalidArgument
                    }
                    _ => ScStatus::Internal,
                };
            }
        };
        let token = match next_handle() {
            Ok(token) => token,
            Err(status) => return status,
        };
        match lock(manifest_lists(), "manifest list") {
            Ok(mut registry) => registry.insert(
                token,
                ManifestListEntry {
                    files,
                    owner: engine,
                },
            ),
            Err(status) => return status,
        };
        unsafe { *out_list = token };
        ScStatus::Ok
    })
}

/// Reports how many files a list holds.
///
/// # Safety
/// `out_count` must point to writable storage for one `u32`.
#[no_mangle]
pub unsafe extern "C" fn sc_manifest_files_count(list: u64, out_count: *mut u32) -> ScStatus {
    catch_abi(|| {
        if out_count.is_null() {
            set_error("manifest file count output is null");
            return ScStatus::InvalidArgument;
        }
        let guard = match lock(manifest_lists(), "manifest list") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&list) else {
            return invalid_handle("manifest list");
        };
        let count = u32::try_from(entry.files.len()).unwrap_or(u32::MAX);
        unsafe { *out_count = count };
        ScStatus::Ok
    })
}

/// Reads one file row by index.
///
/// # Safety
/// `out` must point to a readable-to-writable [`ScManifestFileRow`] whose first field is the caller's declared
/// size.
#[no_mangle]
pub unsafe extern "C" fn sc_manifest_file_read(
    list: u64,
    index: u32,
    out: *mut ScManifestFileRow,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("manifest file row output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        let full = std::mem::size_of::<ScManifestFileRow>() as u32;
        if declared < full {
            set_error("manifest file row struct size is below the supported size");
            return ScStatus::InvalidStructSize;
        }
        let guard = match lock(manifest_lists(), "manifest list") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&list) else {
            return invalid_handle("manifest list");
        };
        let Some(file) = entry
            .files
            .get(usize::try_from(index).unwrap_or(usize::MAX))
        else {
            set_error("manifest file index is outside the list");
            return ScStatus::InvalidArgument;
        };
        let row = ScManifestFileRow {
            struct_size: declared,
            reserved: 0,
            state: manifest_file_state::PRESENT,
            flags: file.flags,
            size: file.size,
            chunk_count: file.chunk_count,
            reserved2: 0,
        };
        unsafe { std::ptr::write(out, row) };
        ScStatus::Ok
    })
}

/// Copies one file's manifest path, two passes when the caller's buffer is too small.
///
/// `*out_length` always receives the path's full length, so a caller that saw [`ScStatus::BufferTooSmall`] can
/// size a buffer and call again. Nothing is truncated silently.
///
/// # Safety
/// `buffer` must point to `capacity` writable bytes when `capacity` is non-zero, and `out_length` to writable
/// storage for one `u64`.
#[no_mangle]
pub unsafe extern "C" fn sc_manifest_file_path_copy(
    list: u64,
    index: u32,
    buffer: *mut u8,
    capacity: usize,
    out_length: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() {
            set_error("manifest file path length output is null");
            return ScStatus::InvalidArgument;
        }
        if capacity != 0 && buffer.is_null() {
            set_error("manifest file path buffer is null");
            return ScStatus::InvalidArgument;
        }
        let guard = match lock(manifest_lists(), "manifest list") {
            Ok(registry) => registry,
            Err(status) => return status,
        };
        let Some(entry) = guard.get(&list) else {
            return invalid_handle("manifest list");
        };
        let Some(file) = entry
            .files
            .get(usize::try_from(index).unwrap_or(usize::MAX))
        else {
            set_error("manifest file index is outside the list");
            return ScStatus::InvalidArgument;
        };
        let bytes = file.path.as_bytes();
        let count = bytes.len().min(capacity);
        if count != 0 {
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, count) };
        }
        unsafe { *out_length = bytes.len() as u64 };
        if count == bytes.len() {
            ScStatus::Ok
        } else {
            ScStatus::BufferTooSmall
        }
    })
}

/// Retires a list. Repeating release reports invalid handle and never dereferences it.
#[no_mangle]
pub extern "C" fn sc_manifest_files_release(list: u64) -> ScStatus {
    catch_abi(|| {
        let removed = match lock(manifest_lists(), "manifest list") {
            Ok(mut registry) => registry.remove(&list),
            Err(status) => return status,
        };
        if removed.is_some() {
            ScStatus::Ok
        } else {
            invalid_handle("manifest list")
        }
    })
}

#[cfg(test)]
pub(crate) fn register_list_for_test(files: Vec<ManifestFileSummary>, owner: u64) -> u64 {
    let token = next_handle().expect("test handle");
    lock(manifest_lists(), "manifest list")
        .expect("registry")
        .insert(token, ManifestListEntry { files, owner });
    token
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SlotPasswordProvider;
    use std::sync::Arc;

    fn files() -> Vec<ManifestFileSummary> {
        vec![
            ManifestFileSummary {
                path: "preview.jpg".to_owned(),
                size: 11,
                flags: 0,
                chunk_count: 1,
            },
            ManifestFileSummary {
                path: "video/scene.mp4".to_owned(),
                size: 4_321,
                flags: 1 << 2,
                chunk_count: 7,
            },
        ]
    }

    fn engine_without_a_plane() -> u64 {
        let engine = sc_content::ContentEngine::new(sc_content::ContentEngineOptions::default())
            .expect("engine");
        crate::register_engine_for_test(engine, Arc::new(SlotPasswordProvider::new()))
            .expect("registered")
    }

    #[test]
    fn a_list_request_is_validated_and_gated_on_the_data_plane() {
        let engine = engine_without_a_plane();
        let request = ScManifestFilesRequest {
            struct_size: std::mem::size_of::<ScManifestFilesRequest>() as u32,
            app_id: 7,
            depot_id: 8,
            manifest_id: 9,
            ..ScManifestFilesRequest::default()
        };
        let mut list = 0_u64;
        assert_eq!(
            unsafe { sc_manifest_files_open(engine, &request, &mut list) },
            ScStatus::Unsupported
        );
        assert_eq!(list, 0);

        // A zero identity is a caller error before any capability is consulted.
        let mut zero = request;
        zero.depot_id = 0;
        assert_eq!(
            unsafe { sc_manifest_files_open(engine, &zero, &mut list) },
            ScStatus::InvalidArgument
        );

        // A declared size below this family's struct is refused rather than guessed.
        let mut short = request;
        short.struct_size = 8;
        assert_eq!(
            unsafe { sc_manifest_files_open(engine, &short, &mut list) },
            ScStatus::InvalidStructSize
        );

        assert_eq!(
            unsafe { sc_manifest_files_open(engine, std::ptr::null(), &mut list) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_manifest_files_open(engine, &request, std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );
        assert_eq!(unsafe { crate::sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn a_list_reads_its_rows_and_paths_in_two_passes() {
        let list = register_list_for_test(files(), 4242);
        let mut count = u32::MAX;
        assert_eq!(
            unsafe { sc_manifest_files_count(list, &mut count) },
            ScStatus::Ok
        );
        assert_eq!(count, 2);

        let mut row = ScManifestFileRow {
            struct_size: std::mem::size_of::<ScManifestFileRow>() as u32,
            ..ScManifestFileRow::default()
        };
        assert_eq!(
            unsafe { sc_manifest_file_read(list, 1, &mut row) },
            ScStatus::Ok
        );
        assert_eq!(row.state, manifest_file_state::PRESENT);
        assert_eq!(row.size, 4_321);
        assert_eq!(row.flags, 1 << 2);
        assert_eq!(row.chunk_count, 7);

        // An index outside the list is a caller error, not an absent row.
        let mut out_of_range = row;
        assert_eq!(
            unsafe { sc_manifest_file_read(list, 2, &mut out_of_range) },
            ScStatus::InvalidArgument
        );

        // A short row struct is refused rather than filled partially.
        let mut short = ScManifestFileRow {
            struct_size: 4,
            ..ScManifestFileRow::default()
        };
        assert_eq!(
            unsafe { sc_manifest_file_read(list, 0, &mut short) },
            ScStatus::InvalidStructSize
        );

        // First pass: no buffer, so the required length comes back and no bytes move.
        let mut length = u64::MAX;
        assert_eq!(
            unsafe { sc_manifest_file_path_copy(list, 1, std::ptr::null_mut(), 0, &mut length) },
            ScStatus::BufferTooSmall
        );
        assert_eq!(length, "video/scene.mp4".len() as u64);

        // Second pass: a buffer that covers the path is a complete copy.
        let mut buffer = vec![0_u8; usize::try_from(length).expect("length")];
        assert_eq!(
            unsafe {
                sc_manifest_file_path_copy(list, 1, buffer.as_mut_ptr(), buffer.len(), &mut length)
            },
            ScStatus::Ok
        );
        assert_eq!(
            std::str::from_utf8(&buffer).expect("utf-8"),
            "video/scene.mp4"
        );

        assert_eq!(sc_manifest_files_release(list), ScStatus::Ok);
        assert_eq!(
            unsafe { sc_manifest_files_count(list, &mut count) },
            ScStatus::InvalidHandle
        );
    }

    #[test]
    fn releasing_an_engine_retires_the_lists_it_produced() {
        let engine = engine_without_a_plane();
        let list = register_list_for_test(files(), engine);
        assert_eq!(unsafe { crate::sc_engine_release(engine) }, ScStatus::Ok);
        let mut count = u32::MAX;
        assert_eq!(
            unsafe { sc_manifest_files_count(list, &mut count) },
            ScStatus::InvalidHandle
        );
    }
}
