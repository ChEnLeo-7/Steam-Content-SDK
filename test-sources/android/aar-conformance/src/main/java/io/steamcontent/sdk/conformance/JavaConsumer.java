package io.steamcontent.sdk.conformance;

import io.steamcontent.sdk.EventKind;
import io.steamcontent.sdk.PreviewStream;
import io.steamcontent.sdk.SteamContentEngine;
import io.steamcontent.sdk.WorkshopCommentField;
import io.steamcontent.sdk.WorkshopContentType;
import io.steamcontent.sdk.WorkshopItemField;
import io.steamcontent.sdk.WorkshopOperation;
import io.steamcontent.sdk.WorkshopPage;
import io.steamcontent.sdk.WorkshopResult;
import io.steamcontent.sdk.WorkshopSort;
import io.steamcontent.sdk.WorkshopTextField;
import io.steamcontent.sdk.WorkshopTrendWindow;
import java.util.Collections;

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

    /** Compiles the Workshop read surface from Java, including the two source-compatible overloads. */
    void compileWorkshopReads() {
        try (SteamContentEngine engine = SteamContentEngine.create(8)) {
            SteamContentEngine.WorkshopCapabilities capabilities = engine.workshopCapabilities();
            if (capabilities != null && capabilities.providerSupports(WorkshopOperation.DETAILS)) {
                try (WorkshopResult item = engine.openWorkshopItem(42L)) {
                    SteamContentEngine.WorkshopFieldValue field =
                        item.field(WorkshopItemField.TITLE);
                    String title = item.text(WorkshopTextField.TITLE);
                    if (field.getLength() >= 0 && title != null) {
                        title.length();
                    }
                }
            }
            try (
                WorkshopPage page =
                    engine.workshopSearch(
                        new SteamContentEngine.WorkshopSearchRequest(
                            20,
                            WorkshopSort.MOST_RECENT,
                            WorkshopTrendWindow.DEFAULT,
                            0,
                            7L,
                            "query",
                            Collections.singletonList(WorkshopContentType.ITEM),
                            Collections.singletonList("horror")
                        )
                    )
            ) {
                SteamContentEngine.WorkshopPageState state = page.state();
                if (page.size() > 0 && state.getCount() >= 0) {
                    page.field(0, WorkshopItemField.ITEM);
                    page.text(0, WorkshopTextField.TITLE);
                }
            }
            try (
                WorkshopPage comments =
                    engine.workshopComments(new SteamContentEngine.WorkshopCommentsRequest(42L, 20))
            ) {
                comments.text(0, WorkshopCommentField.BODY);
            }
        }
    }
}
