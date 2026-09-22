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
import io.steamcontent.sdk.SessionTransportKind;
import io.steamcontent.sdk.SteamChunkCodec;
import io.steamcontent.sdk.SteamContentEngine;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;

public final class ConformanceInstrumentation extends Instrumentation {
    private static final String TAG = "ScAarConformance";
    private static final String SUCCESS = "SC_ANDROID_AAR_DEVICE_RUNTIME_OK";

    @Override
    public void onCreate(Bundle arguments) {
        super.onCreate(arguments);
        start();
    }

    @Override
    public void onStart() {
        Bundle result = new Bundle();
        try {
            runConformance();
            result.putString("stream", SUCCESS + " abi=" + SteamContentEngine.REQUIRED_ABI_MAJOR);
            Log.i(TAG, SUCCESS);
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
