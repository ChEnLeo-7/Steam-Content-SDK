package io.steamcontent.sdk.conformance.device;

import android.app.Activity;
import android.app.Instrumentation;
import android.os.Bundle;
import android.util.Log;
import io.steamcontent.sdk.AbiFeature;
import io.steamcontent.sdk.EngineCapability;
import io.steamcontent.sdk.PreviewStream;
import io.steamcontent.sdk.SessionCapabilityBits;
import io.steamcontent.sdk.SessionMode;
import io.steamcontent.sdk.SessionEventKind;
import io.steamcontent.sdk.SessionState;
import io.steamcontent.sdk.SessionTransportKind;
import io.steamcontent.sdk.SteamSession;
import io.steamcontent.sdk.TaskEventKind;
import io.steamcontent.sdk.SteamChunkCodec;
import io.steamcontent.sdk.SteamDownloadTask;
import io.steamcontent.sdk.SteamContentEngine;
import io.steamcontent.sdk.WorkshopItemField;
import io.steamcontent.sdk.WorkshopResult;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;

public final class ConformanceInstrumentation extends Instrumentation {
    private static final String TAG = "ScAarConformance";
    private static final String SUCCESS = "SC_ANDROID_AAR_DEVICE_RUNTIME_OK";
    private static final long SESSION_PROBE_TIMEOUT_MS = 90_000L;

    /**
     * A host-supplied CM endpoint, as `-e cmCandidate host:port`, or null for "let the SDK discover".
     *
     * The blocked network this device sits on never completes directory discovery, so a run that must reach a
     * real CM has to be handed an endpoint. The value is a public address, never a credential.
     */
    private String suppliedCandidate;

    @Override
    public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        String candidate = arguments == null ? null : arguments.getString("cmCandidate");
        suppliedCandidate = candidate == null || candidate.isEmpty() ? null : candidate;
        start();
    }

    @Override
    public void onStart() {
        Bundle result = new Bundle();
        try {
            runConformance();
            byte[] trustBundle = systemTrustBundle();
            String reachability = runReachabilityProbe(suppliedCandidate);
            String probeCandidate = firstCandidate(suppliedCandidate);
            String session = runSessionProbe(trustBundle, probeCandidate);
            String route = runRouteProbe(trustBundle, probeCandidate);
            String dataPlane =
                runDataPlaneProbe(
                    trustBundle,
                    getContext().getFilesDir().getAbsolutePath() + "/sc-sdk-probe",
                    probeCandidate
                );
            result.putString(
                "stream",
                SUCCESS + " abi=" + SteamContentEngine.REQUIRED_ABI_MAJOR + " candidate=" + (suppliedCandidate != null)
            );
            result.putString("reachability", reachability);
            result.putString("session", session);
            result.putString("route", route);
            result.putString("dataPlane", dataPlane);
            Log.i(TAG, SUCCESS);
            Log.i(TAG, reachability);
            Log.i(TAG, session);
            Log.i(TAG, route);
            Log.i(TAG, dataPlane);
            finish(Activity.RESULT_OK, result);
        } catch (Throwable failure) {
            String detail = failure.getClass().getName() + ": " + failure.getMessage();
            result.putString("stream", "SC_ANDROID_AAR_DEVICE_RUNTIME_FAILED " + detail);
            Log.e(TAG, "SC_ANDROID_AAR_DEVICE_RUNTIME_FAILED", failure);
            finish(Activity.RESULT_CANCELED, result);
        }
    }

    private static void runConformance() {
        require(
            SteamContentEngine.nativeAbiMajor() == SteamContentEngine.REQUIRED_ABI_MAJOR,
            "ABI major mismatch"
        );

        SteamContentEngine engine = SteamContentEngine.create(8);
        try {
            engine.start();
            require(engine.poll(0) == null, "unexpected event before stream creation");

            // Frame negotiation (ADR 0024): the library reports its features, the engine reports its
            // capabilities, and a family bit stays clear until that family lands.
            require(
                (SteamContentEngine.abiFeatures() & AbiFeature.CHUNK_PRIMITIVES) != 0,
                "chunk primitives feature not reported"
            );
            require(
                (SteamContentEngine.abiFeatures() & AbiFeature.CAPABILITY_QUERY) != 0,
                "capability query feature not reported"
            );
            SteamContentEngine.Info info = engine.info();
            require(
                info.getAbiMajor() == SteamContentEngine.REQUIRED_ABI_MAJOR,
                "engine info reported a different ABI major"
            );
            require(info.getState() == 1, "engine info did not report the running state");
            require(info.supports(EngineCapability.TASK_HANDLES), "task handle capability missing");
            // This engine is built without a session provider, so the session family must report itself
            // unavailable rather than handing out a handle that cannot do anything.
            require(
                !info.supports(EngineCapability.SESSION),
                "session capability is claimed without a session provider"
            );
            require(engine.openSession() == null, "a provider-less engine handed out a session handle");

            // Settings-based creation: mode NONE needs no trust bundle, and a session mode without roots is a
            // typed argument failure rather than a permissive fallback.
            SteamContentEngine settingsEngine =
                SteamContentEngine.createWithSession(
                    new SteamContentEngine.SessionOptions(
                        8,
                        null,
                        SessionMode.NONE,
                        SessionTransportKind.STEAM3,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0
                    )
                );
            require(
                settingsEngine.info().supports(EngineCapability.TASK_HANDLES),
                "a settings-created engine is unusable"
            );
            require(
                settingsEngine.openSession() == null,
                "a settings-created engine without a session mode handed out a session"
            );
            settingsEngine.close();
            boolean rejectedSessionMode = false;
            try {
                SteamContentEngine.createWithSession(
                    new SteamContentEngine.SessionOptions(
                        8,
                        null,
                        SessionMode.ANONYMOUS,
                        SessionTransportKind.STEAM3,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0
                    )
                );
            } catch (IllegalArgumentException | IllegalStateException expected) {
                rejectedSessionMode = true;
            }
            require(rejectedSessionMode, "a session mode without trust roots must be rejected");

            // A download needs a data plane: a provider-less engine must refuse with a typed failure.
            boolean rejectedDownload = false;
            try {
                engine.startDownload(7L, 8L, 9L);
            } catch (IllegalStateException expected) {
                rejectedDownload = true;
            }
            require(rejectedDownload, "a provider-less engine handed out a download task");

            // A storage root without an authorizing session is refused instead of silently ignored.
            boolean rejectedDataPlane = false;
            try {
                SteamContentEngine.createWithSession(
                    new SteamContentEngine.SessionOptions(
                        8,
                        null,
                        SessionMode.NONE,
                        SessionTransportKind.STEAM3,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        null,
                        "/tmp/sc-device-root",
                        null
                    )
                );
            } catch (IllegalStateException expected) {
                rejectedDataPlane = true;
            }
            require(rejectedDataPlane, "a storage root without an account session was accepted");
            require(
                SessionCapabilityBits.MAINTENANCE == (1L << 8),
                "session capability constants drifted from the C ABI"
            );

            byte[] source = "0123456789abcdef".getBytes(StandardCharsets.US_ASCII);
            PreviewStream stream = engine.openPreviewStream(source);
            try {
                byte[] destination = new byte[] {0x55, 0x55, 0x55, 0x55, 0x55, 0x55};
                int read = stream.readAt(5, destination, 1, 4);
                require(read == 4, "range read returned " + read);
                require(
                    Arrays.equals(destination, new byte[] {0x55, 0x35, 0x36, 0x37, 0x38, 0x55}),
                    "range read copied incorrect bytes"
                );
                require(stream.readAt(source.length, destination, 0, destination.length) == 0, "EOF read was nonzero");
            } finally {
                stream.close();
            }

            expectIllegalState(
                () -> stream.readAt(0, new byte[1]),
                "closed stream accepted a read"
            );
            stream.close();
            require(engine.poll(0) == null, "unexpected event after stream close");
        } finally {
            engine.close();
        }

        expectIllegalState(engine::start, "closed engine accepted start");
        engine.close();

        // Chunk content primitives: a stored payload round-trips and the checksum rule is the
        // documented Steam Adler-32 variant, so a mismatch is detected rather than accepted.
        byte[] chunk = "wallhub chunk fixture payload".getBytes(StandardCharsets.US_ASCII);
        int checksum = SteamChunkCodec.checksum(chunk);
        require(SteamChunkCodec.verify(chunk, checksum), "checksum verify rejected matching bytes");
        require(!SteamChunkCodec.verify(chunk, checksum ^ 0x1), "checksum verify accepted a mismatch");
        byte[] decoded = SteamChunkCodec.decode(chunk, new byte[0], checksum, chunk.length);
        require(Arrays.equals(decoded, chunk), "chunk decode changed stored bytes");
        require(
            SteamChunkCodec.decode(chunk, new byte[0], checksum, chunk.length).length == chunk.length,
            "chunk decode returned the wrong length"
        );
        try {
            SteamChunkCodec.decode(chunk, new byte[0], checksum ^ 0x1, chunk.length);
            throw new AssertionError("chunk decode accepted a mismatched checksum");
        } catch (IllegalStateException expected) {
            // The native layer reports a checksum disagreement as a typed failure.
        }
        try {
            SteamChunkCodec.decode(
                chunk,
                new byte[0],
                checksum,
                SteamChunkCodec.MAX_DECODED_CHUNK_BYTES + 1
            );
            throw new AssertionError("chunk decode accepted an output above its allocation ceiling");
        } catch (IllegalArgumentException expected) {
            // Refused before JNI can allocate the attacker-declared output array.
        }
    }

    /**
     * Builds a PEM bundle from the platform trust store.
     *
     * Android keeps system roots as individual **PEM** files, while the SDK takes one bundle; concatenating
     * them keeps the platform conversion in the adapter where it belongs. Re-encoding them (a first attempt
     * assumed DER) produces a bundle with zero usable roots, which the SDK rejects as an argument error rather
     * than silently trusting nothing.
     */
    private static byte[] systemTrustBundle() throws Exception {
        java.io.File directory = new java.io.File("/system/etc/security/cacerts");
        java.io.File[] files = directory.listFiles();
        if (files == null || files.length == 0) {
            throw new IllegalStateException("the platform trust store is unavailable");
        }
        java.util.Arrays.sort(files);
        StringBuilder pem = new StringBuilder();
        for (java.io.File file : files) {
            pem.append(new String(java.nio.file.Files.readAllBytes(file.toPath()), StandardCharsets.US_ASCII));
            pem.append('\n');
        }
        return pem.toString().getBytes(StandardCharsets.US_ASCII);
    }

    /**
     * Runs the session family on this device through the AAR.
     *
     * This is a contract and reachability probe, not a product path: it reports whether the SDK can bootstrap
     * a session from the platform trust store and reach an authenticated anonymous session over this device's
     * network. A transport failure is reported rather than thrown, because it says something about the network
     * rather than about the binding.
     */
    /**
     * Reports, per supplied endpoint, whether this device can open a TCP connection at all.
     *
     * A logon-stage network failure cannot distinguish "the endpoint is unreachable" from "the endpoint
     * answered and the protocol timed out", and the Android adapter needs that distinction: the platform's
     * own route supplies a resolved address, so the SDK must be able to use one. Several endpoints are tested
     * in one run so a whole candidate list is answered without one process per address. Only the index, the
     * port, and the outcome are reported; the address stays local.
     */
    private String runReachabilityProbe(String supplied) {
        if (supplied == null) {
            return "SC_ANDROID_CM_TCP_SKIPPED reason=no-candidate";
        }
        StringBuilder report = new StringBuilder();
        int index = 0;
        for (String entry : supplied.split("[,\\n]")) {
            String candidate = entry.trim();
            if (candidate.isEmpty()) {
                continue;
            }
            int separator = candidate.lastIndexOf(':');
            String host = separator > 0 ? candidate.substring(0, separator) : "";
            String portText = separator > 0 ? candidate.substring(separator + 1) : "";
            if (host.isEmpty() || portText.isEmpty()) {
                appendLine(report, "SC_ANDROID_CM_TCP_RESULT index=" + index + " ok=false reason=invalid-candidate");
                index++;
                continue;
            }
            java.net.Socket socket = new java.net.Socket();
            String outcome;
            try {
                socket.connect(new java.net.InetSocketAddress(host, Integer.parseInt(portText)), 6_000);
                outcome = "SC_ANDROID_CM_TCP_RESULT index=" + index + " port=" + portText + " ok=true";
            } catch (Throwable failure) {
                outcome =
                    "SC_ANDROID_CM_TCP_RESULT index=" +
                    index +
                    " port=" +
                    portText +
                    " ok=false reason=" +
                    failure.getClass().getSimpleName();
            } finally {
                try {
                    socket.close();
                } catch (Throwable ignored) {
                    // Closing a socket that never connected is best-effort.
                }
            }
            appendLine(report, outcome);
            index++;
        }
        return report.length() == 0 ? "SC_ANDROID_CM_TCP_SKIPPED reason=empty-candidate-list" : report.toString();
    }

    /**
     * The first endpoint of a candidate list, which is the one the SDK probes are handed.
     *
     * A comma-separated list is a reachability sweep, and the SDK takes its candidates newline-separated, so
     * one run can map the network and still exercise the session path with a single real endpoint.
     */
    private static String firstCandidate(String supplied) {
        if (supplied == null) {
            return null;
        }
        for (String entry : supplied.split("[,\\n]")) {
            String candidate = entry.trim();
            if (!candidate.isEmpty()) {
                return candidate;
            }
        }
        return null;
    }

    private static void appendLine(StringBuilder report, String line) {
        if (report.length() > 0) {
            report.append('\n');
        }
        report.append(line);
    }

    private static String runSessionProbe(byte[] trustBundle, String candidate) {
        SteamContentEngine engine;
        try {
            engine =
                SteamContentEngine.createWithSession(
                    new SteamContentEngine.SessionOptions(
                        64,
                        trustBundle,
                        SessionMode.ANONYMOUS,
                        SessionTransportKind.STEAM3,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        candidate
                    )
                );
        } catch (Throwable failure) {
            // The SDK's own diagnostic text is redacted by construction; it never carries host or secret data.
            return (
                "SC_ANDROID_SESSION_FAILED stage=create reason=" +
                failure.getClass().getSimpleName() +
                " detail=" +
                failure.getMessage()
            );
        }
        try {
            SteamSession session = engine.openSession();
            if (session == null) {
                return "SC_ANDROID_SESSION_FAILED stage=open reason=no-session";
            }
            if (!session.capabilities().supports(SessionCapabilityBits.ANONYMOUS_LOGIN)) {
                return "SC_ANDROID_SESSION_FAILED stage=capabilities reason=no-anonymous-login";
            }
            session.beginAnonymousLogon();
            long deadline = System.currentTimeMillis() + SESSION_PROBE_TIMEOUT_MS;
            while (System.currentTimeMillis() < deadline) {
                SteamSession.Event event = session.pollEvent(500);
                if (event == null) {
                    continue;
                }
                if (
                    event.getKind() == SessionEventKind.STATE_CHANGED &&
                    event.getValue() == SessionState.AUTHENTICATED
                ) {
                    session.logout();
                    return "SC_ANDROID_SESSION_OK state=authenticated";
                }
                if (event.getKind() == SessionEventKind.COMMAND_FAILED) {
                    return (
                        "SC_ANDROID_SESSION_FAILED stage=logon ordinal=" +
                        event.getValue() +
                        " diagnostic=" +
                        session.lastError()
                    );
                }
            }
            return "SC_ANDROID_SESSION_FAILED stage=timeout state=" + session.state();
        } catch (Throwable failure) {
            return "SC_ANDROID_SESSION_FAILED stage=probe reason=" + failure.getClass().getSimpleName();
        } finally {
            engine.close();
        }
    }

    /**
     * Proves that a host-supplied CM route is honoured on this device.
     *
     * The route points at a loopback port nothing listens on, so the expected outcome is a logon-stage network
     * failure. Reaching the logon stage at all is the point: with the route supplied, creation performs no
     * directory request, which is the blocked step on this network.
     */
    private static String runRouteProbe(byte[] trustBundle, String suppliedCandidate) {
        String candidate = suppliedCandidate == null ? "127.0.0.1:27017" : suppliedCandidate;
        SteamContentEngine engine;
        try {
            engine =
                SteamContentEngine.createWithSession(
                    new SteamContentEngine.SessionOptions(
                        64,
                        trustBundle,
                        SessionMode.ANONYMOUS,
                        SessionTransportKind.STEAM3,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        candidate
                    )
                );
        } catch (Throwable failure) {
            return (
                "SC_ANDROID_ROUTE_FAILED stage=create reason=" +
                failure.getClass().getSimpleName() +
                " detail=" +
                failure.getMessage()
            );
        }
        try {
            SteamSession session = engine.openSession();
            if (session == null) {
                return "SC_ANDROID_ROUTE_FAILED stage=open reason=no-session";
            }
            session.beginAnonymousLogon();
            long deadline = System.currentTimeMillis() + 30_000L;
            while (System.currentTimeMillis() < deadline) {
                SteamSession.Event event = session.pollEvent(500);
                if (event == null) {
                    continue;
                }
                if (
                    event.getKind() == SessionEventKind.STATE_CHANGED &&
                    event.getValue() == SessionState.AUTHENTICATED
                ) {
                    return "SC_ANDROID_ROUTE_OK state=authenticated supplied=" + (suppliedCandidate != null);
                }
                if (event.getKind() == SessionEventKind.COMMAND_FAILED) {
                    // Reaching this stage proves discovery was skipped for the supplied route.
                    return "SC_ANDROID_ROUTE_EXERCISED stage=logon ordinal=" + event.getValue();
                }
            }
            return "SC_ANDROID_ROUTE_EXERCISED stage=timeout state=" + session.state();
        } catch (Throwable failure) {
            return "SC_ANDROID_ROUTE_FAILED stage=probe reason=" + failure.getClass().getSimpleName();
        } finally {
            engine.close();
        }
    }

    /**
     * Proves the Rust data plane is composed on this device.
     *
     * An account session with a host route and a storage root installs the SDK's own download provider without
     * any network work at creation time, so the engine must report both the session and the download-control
     * capabilities. The download itself then fails at the route, which is the point: the wiring is exercised,
     * and a real download needs a real account reading from the operator.
     */
    private static String runDataPlaneProbe(byte[] trustBundle, String storageRoot, String suppliedCandidate) {
        String candidate = suppliedCandidate == null ? "127.0.0.1:27017" : suppliedCandidate;
        SteamContentEngine engine;
        try {
            engine =
                SteamContentEngine.createWithSession(
                    new SteamContentEngine.SessionOptions(
                        64,
                        trustBundle,
                        SessionMode.ACCOUNT,
                        SessionTransportKind.STEAM3,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        candidate,
                        storageRoot,
                        null
                    )
                );
        } catch (Throwable failure) {
            return (
                "SC_ANDROID_DATA_PLANE_FAILED stage=create reason=" +
                failure.getClass().getSimpleName() +
                " detail=" +
                failure.getMessage()
            );
        }
        try {
            SteamContentEngine.Info info = engine.info();
            boolean sessionCapability = info.supports(EngineCapability.SESSION);
            boolean downloadCapability = info.supports(EngineCapability.DOWNLOAD_CONTROL);
            if (!sessionCapability || !downloadCapability) {
                return (
                    "SC_ANDROID_DATA_PLANE_FAILED stage=capabilities session=" +
                    sessionCapability +
                    " download=" +
                    downloadCapability
                );
            }
            engine.start();
            if (engine.openSession() == null) {
                return "SC_ANDROID_DATA_PLANE_FAILED stage=open";
            }
            // The Workshop family reports a provider mask and the ABI's own implemented mask; a session-backed
            // engine must answer both, and a host gates on their intersection. The report is kept for the read
            // section below, which the same gate decides whether to attempt.
            SteamContentEngine.WorkshopCapabilities capabilities = null;
            StringBuilder workshop = new StringBuilder();
            try {
                capabilities = engine.workshopCapabilities();
                workshop.append(
                    "SC_ANDROID_WORKSHOP_CAPABILITIES provider=0x" +
                    Long.toHexString(capabilities.getProvider()) +
                    " abi=0x" +
                    Long.toHexString(capabilities.getAbi()) +
                    " known=0x" +
                    Long.toHexString(capabilities.getKnown())
                );
                Log.i(TAG, workshop.toString());
            } catch (Throwable failure) {
                // A provider-less engine answers null, which is a reading rather than a failure of the probe.
                Log.i(
                    TAG,
                    "SC_ANDROID_WORKSHOP_CAPABILITIES unavailable reason=" +
                    failure.getClass().getSimpleName()
                );
            }
            // The writes are reachable through the same binding. Without a signed-in account the provider
            // refuses, and that refusal must arrive as a typed failure rather than a crash or a silent false.
            try {
                engine.setSubscribed(9_000_000_001L, 76_561_198_000_000_000L, true);
                Log.i(TAG, "SC_ANDROID_WORKSHOP_MUTATION outcome=confirmed");
            } catch (Throwable failure) {
                Log.i(
                    TAG,
                    "SC_ANDROID_WORKSHOP_MUTATION outcome=failed reason=" +
                    failure.getClass().getSimpleName()
                );
            }
            // The Kotlin guard rejects a nonsensical request before any native call, which is the cheap half of
            // the same contract.
            try {
                engine.setSubscribed(0L, 1L, true);
                Log.i(TAG, "SC_ANDROID_WORKSHOP_VALIDATION outcome=accepted");
            } catch (IllegalArgumentException expected) {
                Log.i(TAG, "SC_ANDROID_WORKSHOP_VALIDATION outcome=rejected");
            }
            // The read surface: the capability report above gates it, details resolves one fixed synthetic item
            // into a result handle, and each field is then read one at a time. Without live credentials the
            // provider refuses before any network work, so a typed refusal is the expected reading on this
            // loopback route; a provider that can serve the read reports how many fields the table answered.
            if (capabilities == null) {
                Log.i(TAG, "SC_ANDROID_WORKSHOP_READ outcome=unavailable");
            } else {
                try (WorkshopResult item = engine.openWorkshopItem(9_000_000_001L)) {
                    int fields = 0;
                    for (
                        int ordinal = WorkshopItemField.ITEM;
                        ordinal <= WorkshopItemField.CONTENT_MANIFEST;
                        ordinal++
                    ) {
                        item.field(ordinal);
                        fields++;
                    }
                    Log.i(TAG, "SC_ANDROID_WORKSHOP_READ outcome=read fields=" + fields);
                } catch (Throwable failure) {
                    Log.i(
                        TAG,
                        "SC_ANDROID_WORKSHOP_READ outcome=refused reason=" +
                        failure.getClass().getSimpleName()
                    );
                }
            }
            // Item resolution needs no credential of its own to be observed: it reads the item's details and
            // the session's product-info facts, so on this engine without a signed-in account it must report a
            // typed refusal that names a resolution stage rather than throw something opaque, return a zero
            // identity, or answer a success. Any named stage is a reading, so the probe reports whichever one
            // arrived rather than asserting which stage this device's session reaches.
            try {
                engine.resolveWorkshop(9_000_000_001L);
                Log.i(TAG, "SC_ANDROID_WORKSHOP_RESOLVE outcome=resolved");
            } catch (IllegalStateException refusal) {
                String detail = refusal.getMessage() == null ? "" : refusal.getMessage();
                String prefix = "content resolution failed at ";
                if (detail.startsWith(prefix)) {
                    Log.i(
                        TAG,
                        "SC_ANDROID_WORKSHOP_RESOLVE outcome=refused stage=" +
                        detail.substring(prefix.length()).split(" ", 2)[0]
                    );
                } else {
                    Log.i(TAG, "SC_ANDROID_WORKSHOP_RESOLVE outcome=refused reason=untyped");
                }
            } catch (Throwable failure) {
                Log.i(
                    TAG,
                    "SC_ANDROID_WORKSHOP_RESOLVE outcome=refused reason=" +
                    failure.getClass().getSimpleName()
                );
            }
            // The Kotlin guard rejects a nonsensical request before any native call, which is the cheap half
            // of the same contract the other Workshop probes read.
            try {
                engine.resolveWorkshop(0L);
                Log.i(TAG, "SC_ANDROID_WORKSHOP_RESOLVE_VALIDATION outcome=accepted");
            } catch (IllegalArgumentException expected) {
                Log.i(TAG, "SC_ANDROID_WORKSHOP_RESOLVE_VALIDATION outcome=rejected");
            }
            SteamDownloadTask task = engine.startDownload(7L, 8L, 0L);
            long deadline = System.currentTimeMillis() + 20_000L;
            while (System.currentTimeMillis() < deadline) {
                SteamDownloadTask.Event event = task.pollEvent(500);
                if (event == null) {
                    continue;
                }
                if (event.getKind() == TaskEventKind.FAILED) {
                    return (
                        "SC_ANDROID_DATA_PLANE_EXERCISED download_capability=true failure_ordinal=" +
                        event.getValue()
                    );
                }
                if (event.getKind() == TaskEventKind.COMPLETED) {
                    return "SC_ANDROID_DATA_PLANE_OK completed=true";
                }
            }
            return "SC_ANDROID_DATA_PLANE_EXERCISED download_capability=true stage=timeout";
        } catch (Throwable failure) {
            return (
                "SC_ANDROID_DATA_PLANE_FAILED stage=probe reason=" +
                failure.getClass().getSimpleName() +
                " detail=" +
                failure.getMessage()
            );
        } finally {
            engine.close();
        }
    }

    private static void expectIllegalState(Runnable action, String message) {
        try {
            action.run();
        } catch (IllegalStateException expected) {
            return;
        }
        throw new AssertionError(message);
    }

    private static void require(boolean condition, String message) {
        if (!condition) {
            throw new AssertionError(message);
        }
    }
}
