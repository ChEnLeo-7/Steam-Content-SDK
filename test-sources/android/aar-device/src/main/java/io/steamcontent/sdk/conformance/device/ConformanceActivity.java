package io.steamcontent.sdk.conformance.device;

import android.app.Activity;
import android.os.Bundle;
import android.widget.TextView;

public final class ConformanceActivity extends Activity {
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        TextView status = new TextView(this);
        status.setText("Run the conformance instrumentation from scripts/check-android-aar-device.sh");
        setContentView(status);
    }
}
