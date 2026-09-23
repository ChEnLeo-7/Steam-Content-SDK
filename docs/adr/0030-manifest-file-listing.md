# 0030. Manifest file listing: naming a file the host cannot see

- Status: Accepted
- Date: 2026-09-23
- Supersedes: nothing
- Related: ADR 0020 (live-development contract), ADR 0024 (host-facing ABI frame), ADR 0026 (content
  resolution family), ADR 0028 (range streaming family), ADR 0029 (Workshop family),
  `docs/android-range-adapter-spec.md`

## Context

The range family takes the file to stream as a host input: `sc_stream_open` names a manifest file and the
engine answers with a handle over its bytes. That was written on the assumption that a host can name the
file it wants, and for Wallpaper Engine items it usually can, because the public details response carries a
`filename`.

The first product-level run on the device showed the assumption is not general. A video item whose public
details carry a real `hcontent_file` manifest id had an **empty `filename` and no `file_url`**: there is no
host-side source for the in-manifest path at all. The old backend never needed one, because it decoded the
manifest through kSteam and picked the file itself - which is exactly the code the migration is trying to
delete, and which cannot be replaced by asking the host to guess.

There is also a class of manifest the host could never read: one whose file names are encrypted on the wire
is decrypted with the Depot Key inside the SDK, and the Depot Key does not cross the ABI. Any design that
leaves file naming to the host is therefore incomplete for that content.

## Decision

The SDK exposes the **decoded manifest's file list**, and nothing more.

- `list_manifest_files(resolver, content, trust_roots_pem)` resolves the content through the same resolver
  and trust input the range family uses and returns, per file, the relative path exactly as the manifest
  states it, the decoded size, the manifest's own flags, and the chunk count.
- The host-facing family is `sc_manifest_files_open` / `sc_manifest_files_count` / `sc_manifest_file_read` /
  `sc_manifest_file_path_copy` / `sc_manifest_files_release`, with a versioned 32-byte request carrying the
  same identity a stream takes and a 32-byte row. Reads follow the frame: caller-owned buffers, two-pass
  sizing where a short buffer reports `SC_STATUS_BUFFER_TOO_SMALL` with the full length, no host callbacks,
  and a list handle that is a child of the engine that produced it.
- It is part of the **range family's capability**, not a bit of its own: it is available exactly when the
  session-backed data plane is, and an engine without one reports `SC_STATUS_UNSUPPORTED` rather than an
  empty list, because "this engine cannot read a manifest" is a different answer from "this manifest has no
  files".
- The **product rule stays with the product**. The SDK names what the manifest contains; deciding which file
  is a video, or the largest one, belongs to the host's thin adapter, which is where the old backend's rule
  lived too.
- The family is an additive ABI change, so the minor moves 14 -> 15 (ADR 0024), and the Kotlin and Node
  bindings are updated in the same change rather than in a later one.

## Consequences

- A host can now name any file of any manifest-backed item, including an item whose details name nothing and
  a manifest whose file names are encrypted.
- The path a list reports is the path a stream accepts, so the host never normalizes or reconstructs one; a
  file the list did not report is still refused by the stream, which matches the manifest exactly.
- One more handle kind exists (`4` in `sc_handle_release`), retired with its engine like every other child
  handle.
- The listing is a full resolve, so a host that streams right after listing resolves the content twice. That
  is accepted for now: a host that needs both can keep the list open, and a later release may return the
  decoded list alongside the stream rather than as a second resolve.
- Nothing about the Depot Key, a CDN token, or a URL is exposed; only the manifest's own file facts are.
