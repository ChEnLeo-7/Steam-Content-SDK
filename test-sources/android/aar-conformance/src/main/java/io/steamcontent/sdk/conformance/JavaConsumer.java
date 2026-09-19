package io.steamcontent.sdk.conformance;

import io.steamcontent.sdk.EventKind;
import io.steamcontent.sdk.PreviewStream;
import io.steamcontent.sdk.SteamContentEngine;

final class JavaConsumer {
    void compileSurface() {
        try (SteamContentEngine engine = SteamContentEngine.create(8)) {
            engine.start();
            SteamContentEngine.Event event = engine.poll(0);
            if (event != null && event.getKind() == EventKind.TASK_CREATED) {
                event.getId();
            }
            try (PreviewStream stream = engine.openPreviewStream(new byte[] {1, 2, 3})) {
                byte[] destination = new byte[2];
                stream.readAt(1, destination, 0, destination.length);
            }
        }
    }
}
