package dev.olink.pad;

import android.app.Activity;
import android.os.Bundle;

/**
 * Invisible, for a moment: Android lets only the focused app read the
 * clipboard. Used when the overlay can't be shown, and for the
 * notification's "send clipboard" button.
 */
public class ClipReadActivity extends Activity {
    private boolean done;

    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        overridePendingTransition(0, 0);
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (!hasFocus || done) return;
        done = true;
        boolean force = getIntent().getBooleanExtra("force", false);
        SyncService.readNow(this, force);
        finish();
        overridePendingTransition(0, 0);
    }
}
