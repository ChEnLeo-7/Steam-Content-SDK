# Android Tests

This directory is reserved for a standalone Android conformance project. It will package SDK
artifacts, run synthetic fixtures on devices, and test lifecycle/process-death recovery without
adding files to `WallHub for Android`.

`rust-conformance/` is a standalone Rust binary that verifies synthetic Manifest parsing, encrypted
Chunk decoding, checksum validation, and Range reads on an Android ARM64 device. Run it through
`scripts/check-android-device.sh`; the binary is built under the SDK root `target/` directory and
pushed only to `/data/local/tmp` on the selected device.

This native harness establishes device execution evidence for the data-plane primitives. It is not
an AAR, Media3, Android lifecycle, or process-death conformance claim.
