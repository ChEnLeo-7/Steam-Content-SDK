# Isolated Test Sources

This directory contains source code and synthetic inputs used to test the Steam Content SDK
without writing into the sibling `WallHub for Android` or `WallHub for Webview` repositories.

## Layout

- `core/`: cross-platform Rust integration and black-box tests;
- `android/`: standalone Android conformance applications and device tests;
- `webview-node/`: standalone Node/N-API and HTTP Range tests;
- `native/`: C and C++ ABI conformance programs;
- `bindings/`: language-binding installation and behavior tests;
- `fixtures/`: generators and metadata for synthetic or approved sanitized fixtures;
- `harness/`: local fault servers, process-control tools, and test orchestration.

Test programs may read documented public artifacts from this SDK. They must not generate, copy,
modify, or delete files inside either WallHub source repository. Temporary output belongs under the
system temporary directory, SDK `target/`, or SDK `artifacts/`, all outside the WallHub projects.

Do not place credentials, signed URLs, tokens, raw account captures, proprietary content, or
fixtures with unclear provenance here.
