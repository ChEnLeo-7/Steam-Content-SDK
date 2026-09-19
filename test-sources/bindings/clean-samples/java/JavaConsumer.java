package clean.consumer;

import io.steamcontent.sdk.PreviewStream;
import io.steamcontent.sdk.SteamContentEngine;

public final class JavaConsumer {
    public static void main(String[] args) {
        try (SteamContentEngine engine = SteamContentEngine.create(8)) {
            engine.start();
            try (PreviewStream stream = engine.openPreviewStream(new byte[] {4, 5, 6})) {
                byte[] output = new byte[2];
                if (stream.readAt(1, output, 0, output.length) != 2 || output[0] != 5 || output[1] != 6) {
                    throw new IllegalStateException("unexpected AAR stream result");
                }
            }
        }
        System.out.println("clean Java consumer passed");
    }
}
