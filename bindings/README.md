# Binding Status

The native ABI preview is defined in `cpp/include/sc/steam_content.h` and implemented by the
`sc-content-ffi` crate. C# is a managed source preview with a `SafeHandle` and ABI-major check.
Kotlin/Java have an isolated JNI/AAR preview and Android ARM64 APK harness; the Java consumer is
compile-only, while the Kotlin/JNI instrumentation harness has passed on one authorized ARM64 device.
Node has a local Linux x64 N-API preview; it
requires an explicitly supplied addon and never installs a compiler or duplicates data-plane behavior.

These wrappers are `preview`, not `supported`. A binding becomes supported only after clean-sample
installation, ABI conformance, and P0 platform runtime tests pass.

## Quick Start (Local Preview)

These commands verify the current local artifacts. They do not download a package, contact Steam, or
make a publication/support claim.

```bash
./scripts/check-bindings.sh
```

The unified check builds the Linux x64 native producer and ARM64 Android AAR first, then checks clean
consumers against copied artifacts under `target/bindings-clean/`:

- C and C++ include `bindings/cpp/include` and link `libsc_content_ffi.so`.
- .NET uses a local project reference to the managed preview and loads the copied native library.
- Node imports the local `@sc/steam-content` package from the target-only consumer install and receives
  an explicit prebuilt `.node` path.
- Java compiles against `classes.jar` extracted from the local ARM64 AAR.

The consumer phase hides `cargo`, `rustc`, `cc`, and `c++` from `PATH` where feasible. C and C++ are
compiled with compiler paths captured during the producer setup, so their consumer checks prove
artifact linkage rather than a Rust build performed by the consumer.

## Current Preview Boundaries

- C/C++ and .NET are Linux-host ABI previews; only the current local `sc-content-ffi` artifact is
  checked, with no NuGet package or cross-platform native asset matrix.
- Node is a Linux x64 source/package preview. It requires the explicitly supplied local N-API addon;
  import does not compile or download native code, and there are no published prebuilds.
- Java is a JVM compile-surface check against the local ARM64 AAR classes. The clean Java class is not
  executed because the AAR native payload targets Android ARM64. A separate Kotlin/JNI
  instrumentation harness has passed on one authorized ARM64 device; this remains preview evidence
  and does not prove process-death recovery or live Steam behavior.
- The AAR is an offline ARM64 build/host conformance artifact. It is not Maven Central output and does
  not prove Android physical-device or live Steam support.
- No binding is supported or published. Steam control-plane, Workshop, live CDN, and production
  content behavior are outside this clean-sample verification.
