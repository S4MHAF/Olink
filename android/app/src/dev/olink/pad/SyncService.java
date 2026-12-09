package dev.olink.pad;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.graphics.PixelFormat;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PersistableBundle;
import android.os.PowerManager;
import android.os.SystemClock;
import android.provider.Settings;
import android.util.Log;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;
import android.widget.Toast;

import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.util.concurrent.CopyOnWriteArrayList;

/**
 * Runs all the time: the phone link (Rust core), the clipboard both ways,
 * and the notification that keeps Android from stopping it.
 *
 * Phone → tablet: the core hands us the text; we put it on the clipboard.
 *
 * Tablet → phone: Android 10+ lets only the focused app (or the keyboard)
 * read the clipboard. With READ_LOGS (granted over adb) we see the system's
 * "Denying clipboard access to dev.olink.pad" line that every new copy
 * causes for our listener; then a 1-pixel overlay takes focus for a moment,
 * reads the clip and goes away.
 */
public class SyncService extends Service {
    static final String TAG = "olink";
    static final String ACTION_ALLOW = "dev.olink.pad.ALLOW";
    static final String ACTION_DENY = "dev.olink.pad.DENY";
    static final String CH_STATUS = "status";
    static final String CH_PAIR = "pair";
    static final int NOTE_STATUS = 1;
    static final int NOTE_PAIR = 2;

    /** What the screen listens to (QR, status, pairing requests). */
    interface Listener {
        void onEvent(JSONObject ev);
    }

    static final CopyOnWriteArrayList<Listener> listeners = new CopyOnWriteArrayList<>();
    static volatile SyncService instance;

    private final Handler main = new Handler(Looper.getMainLooper());
    private ClipboardManager cm;
    private PowerManager.WakeLock wake;
    private WifiManager.WifiLock wifi;
    private volatile boolean running;
    private Process logcat;
    /** The system's log lines reach us (log access allowed this run). */
    private volatile boolean logOk;

    /** Last text that went either way, so nothing bounces back. */
    private volatile String lastText;
    /** When we last wrote the clipboard ourselves (ignore the echo). */
    private volatile long ourWriteAt;
    private View overlay;
    private String phone = "";
    private boolean connected;

    static void start(Context c) {
        Intent i = new Intent(c, SyncService.class);
        try {
            c.startForegroundService(i);
        } catch (Exception e) {
            Log.w(TAG, "could not start the service: " + e);
        }
    }

    @Override
    public IBinder onBind(Intent i) {
        return null;
    }

    @Override
    public void onCreate() {
        super.onCreate();
        instance = this;
        cm = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
        channels();
        startForeground(NOTE_STATUS, statusNote(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
        running = true;
        Native.start(getFilesDir().getAbsolutePath(), Prefs.name(this), Prefs.pcId(this));
        Thread t = new Thread(this::eventLoop, "olink-events");
        t.setDaemon(true);
        t.start();
        cm.addPrimaryClipChangedListener(clipListener);
        startLogWatch();
        applyLocks();
    }

    @Override
    public int onStartCommand(Intent i, int flags, int startId) {
        if (i != null && i.getAction() != null) {
            int id = i.getIntExtra("id", 0);
            if (ACTION_ALLOW.equals(i.getAction())) answerPair(id, true);
            if (ACTION_DENY.equals(i.getAction())) answerPair(id, false);
        }
        return START_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent rootIntent) {
        // Swiped away from recents: keep running (the service is separate).
        super.onTaskRemoved(rootIntent);
    }

    @Override
    public void onDestroy() {
        running = false;
        instance = null;
        cm.removePrimaryClipChangedListener(clipListener);
        if (logcat != null) logcat.destroy();
        if (wake != null && wake.isHeld()) wake.release();
        if (wifi != null && wifi.isHeld()) wifi.release();
        super.onDestroy();
    }

    void answerPair(int id, boolean allow) {
        Native.answerPair(id, allow);
        nm().cancel(NOTE_PAIR);
    }

    /** CPU and Wi-Fi stay awake while the setting is on. */
    void applyLocks() {
        if (wifi == null) {
            WifiManager wm = (WifiManager) getApplicationContext().getSystemService(WIFI_SERVICE);
            wifi = wm.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "olink:wifi");
            wifi.setReferenceCounted(false);
        }
        if (wake == null) {
            PowerManager pm = (PowerManager) getSystemService(POWER_SERVICE);
            wake = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "olink:link");
            wake.setReferenceCounted(false);
        }
        if (Prefs.keepAwake(this)) {
            if (!wifi.isHeld()) wifi.acquire();
            if (!wake.isHeld()) wake.acquire();
        } else {
            if (wifi.isHeld()) wifi.release();
            if (wake.isHeld()) wake.release();
        }
    }

    // ---- events from the core ------------------------------------------

    private void eventLoop() {
        while (running) {
            String s = Native.nextEvent(1000);
            if (s == null) continue;
            try {
                JSONObject ev = new JSONObject(s);
                main.post(() -> onEvent(ev));
            } catch (Exception e) {
                Log.w(TAG, "bad event: " + e);
            }
        }
    }

    private void onEvent(JSONObject ev) {
        switch (ev.optString("t")) {
            case "clip":
                fromPhone(ev.optString("text"));
                break;
            case "status":
                connected = ev.optBoolean("connected");
                phone = ev.optString("phone");
                nm().notify(NOTE_STATUS, statusNote());
                break;
            case "pair":
                pairNote(ev.optInt("id"), ev.optString("name"), ev.optString("model"));
                break;
            case "pair_done":
                nm().cancel(NOTE_PAIR);
                break;
            default:
                break;
        }
        for (Listener l : listeners) l.onEvent(ev);
    }

    // ---- phone → tablet ----------------------------------------------------

    private void fromPhone(String text) {
        if (!Prefs.share(this) || text.isEmpty()) return;
        lastText = text;
        ourWriteAt = SystemClock.elapsedRealtime();
        try {
            cm.setPrimaryClip(ClipData.newPlainText("O-link", text));
        } catch (Exception e) {
            Log.w(TAG, "could not set the clipboard: " + e);
        }
    }

    // ---- tablet → phone ----------------------------------------------------

    /** Fires directly only while our own window has focus. */
    private final ClipboardManager.OnPrimaryClipChangedListener clipListener = () -> readNow(this, false);

    /** Something new was copied somewhere: go and read it. */
    private void onCopyElsewhere() {
        if (!Prefs.share(this) || !Prefs.autoSend(this)) return;
        if (SystemClock.elapsedRealtime() - ourWriteAt < 1500) return; // our own write
        if (!connected) {
            Log.i(TAG, "copy seen; no phone connected");
            return;
        }
        Log.i(TAG, "copy seen; reading it");
        showReader();
    }

    /** A focusable 1-pixel overlay; reads the clip once it has focus. */
    private void showReader() {
        if (overlay != null) return;
        if (!Settings.canDrawOverlays(this)) {
            Intent i = new Intent(this, ClipReadActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_NO_ANIMATION);
            try {
                startActivity(i);
            } catch (Exception e) {
                Log.w(TAG, "no overlay permission and no background start: " + e);
            }
            return;
        }
        WindowManager wm = (WindowManager) getSystemService(WINDOW_SERVICE);
        View v = new View(this) {
            @Override
            public void onWindowFocusChanged(boolean hasFocus) {
                super.onWindowFocusChanged(hasFocus);
                if (hasFocus) {
                    readNow(SyncService.this, false);
                    removeReader();
                }
            }
        };
        WindowManager.LayoutParams lp = new WindowManager.LayoutParams(
                1, 1,
                WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL
                        | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
                        | WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM,
                PixelFormat.TRANSLUCENT);
        lp.gravity = Gravity.TOP | Gravity.START;
        lp.alpha = 0f;
        try {
            wm.addView(v, lp);
            overlay = v;
            main.postDelayed(this::removeReader, 1500); // never linger
        } catch (Exception e) {
            Log.w(TAG, "overlay: " + e);
        }
    }

    private void removeReader() {
        if (overlay == null) return;
        try {
            ((WindowManager) getSystemService(WINDOW_SERVICE)).removeView(overlay);
        } catch (Exception ignored) {
        }
        overlay = null;
    }

    /**
     * Read the clipboard (works only while one of our windows has focus) and
     * send it if it's new. {@code force}: send even if it went before (the
     * notification button).
     */
    static void readNow(Context c, boolean force) {
        SyncService s = instance;
        if (s == null) return;
        s.readAndSend(force);
    }

    private void readAndSend(boolean force) {
        if (!Prefs.share(this)) return;
        ClipData clip;
        try {
            clip = cm.getPrimaryClip();
        } catch (Exception e) {
            return;
        }
        if (clip == null || clip.getItemCount() == 0) return;
        ClipDescription d = clip.getDescription();
        if (d != null && isSensitive(d)) {
            Log.i(TAG, "clipboard holds a password; not sent");
            return;
        }
        CharSequence cs = clip.getItemAt(0).coerceToText(this);
        if (cs == null) return;
        String text = cs.toString();
        if (text.isEmpty()) return;
        if (!force && text.equals(lastText)) return;
        lastText = text;
        boolean sent = Native.sendClip(text);
        Log.i(TAG, "read " + text.length() + " chars from the clipboard; sent=" + sent);
        if (force) {
            Toast.makeText(this, sent ? "Clipboard dikirim ke HP" : "HP belum terhubung", Toast.LENGTH_SHORT).show();
        }
    }

    /** Password managers mark secrets (Android 13+ and older conventions). */
    private static boolean isSensitive(ClipDescription d) {
        PersistableBundle extras = d.getExtras();
        if (extras == null) return false;
        return extras.getBoolean("android.content.extra.IS_SENSITIVE", false);
    }

    /** Watch the system log for "Denying clipboard access to <us>". */
    private void startLogWatch() {
        if (checkSelfPermission("android.permission.READ_LOGS") != PackageManager.PERMISSION_GRANTED) {
            Log.i(TAG, "READ_LOGS not granted: tablet → phone only from the notification button");
            return;
        }
        Thread t = new Thread(() -> {
            String needle = "clipboard access to " + getPackageName();
            while (running) {
                try {
                    // -T 1: start at the newest line, not the whole history.
                    logcat = new ProcessBuilder("logcat", "-v", "brief", "-T", "1", "ClipboardService:*", "*:S")
                            .redirectErrorStream(true).start();
                    BufferedReader r = new BufferedReader(new InputStreamReader(logcat.getInputStream()));
                    long started = SystemClock.elapsedRealtime();
                    String line;
                    while ((line = r.readLine()) != null) {
                        if (!logOk) Log.i(TAG, "log access ok");
                        logOk = true; // only system lines get through when allowed
                        if (SystemClock.elapsedRealtime() - started < 500) continue; // the old line
                        if (line.contains(needle)) main.post(this::onCopyElsewhere);
                    }
                } catch (Exception e) {
                    Log.w(TAG, "logcat: " + e);
                }
                SystemClock.sleep(2000);
            }
        }, "olink-logcat");
        t.setDaemon(true);
        t.start();
    }

    /**
     * Android 13+ asks "Allow access to all device logs?" each time the app
     * starts, and only while it's on screen: after a restart in the
     * background the answer is no. Opening the app asks again.
     */
    void ensureLogAccess() {
        if (logOk || logcat == null) return;
        logcat.destroy(); // the watcher loop starts a new one, which asks
    }

    // ---- notifications -------------------------------------------------------

    private NotificationManager nm() {
        return (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
    }

    private void channels() {
        NotificationChannel st = new NotificationChannel(CH_STATUS, "Status koneksi", NotificationManager.IMPORTANCE_LOW);
        st.setShowBadge(false);
        NotificationChannel pr = new NotificationChannel(CH_PAIR, "Permintaan pairing", NotificationManager.IMPORTANCE_HIGH);
        nm().createNotificationChannel(st);
        nm().createNotificationChannel(pr);
    }

    private PendingIntent openApp() {
        Intent i = new Intent(this, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        return PendingIntent.getActivity(this, 0, i, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    private Notification statusNote() {
        String text = connected
                ? "Terhubung ke " + (phone.isEmpty() ? "HP" : phone) + " · clipboard tersinkron"
                : "Menunggu HP… buka aplikasi untuk memindai QR";
        Intent send = new Intent(this, ClipReadActivity.class)
                .putExtra("force", true)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_NO_ANIMATION);
        PendingIntent sendPi = PendingIntent.getActivity(this, 1, send, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification.Builder b = new Notification.Builder(this, CH_STATUS)
                .setSmallIcon(R.drawable.ic_stat)
                .setContentTitle("O-link Pad")
                .setContentText(text)
                .setOngoing(true)
                .setShowWhen(false)
                .setContentIntent(openApp());
        if (connected) {
            b.addAction(new Notification.Action.Builder(null, "Kirim clipboard ke HP", sendPi).build());
        }
        if (Build.VERSION.SDK_INT >= 31) b.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        return b.build();
    }

    private void pairNote(int id, String name, String model) {
        PendingIntent allow = PendingIntent.getService(this, 10 + id * 2,
                new Intent(this, SyncService.class).setAction(ACTION_ALLOW).putExtra("id", id), PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent deny = PendingIntent.getService(this, 11 + id * 2,
                new Intent(this, SyncService.class).setAction(ACTION_DENY).putExtra("id", id), PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification n = new Notification.Builder(this, CH_PAIR)
                .setSmallIcon(R.drawable.ic_stat)
                .setContentTitle("Izinkan " + name + " terhubung?")
                .setContentText("Izinkan hanya jika Anda baru saja memindai QR dari HP ini (" + model + ").")
                .setStyle(new Notification.BigTextStyle().bigText("Izinkan hanya jika Anda baru saja memindai QR dari HP ini (" + model + ")."))
                .setContentIntent(openApp())
                .setAutoCancel(true)
                .setTimeoutAfter(60_000)
                .addAction(new Notification.Action.Builder(null, "Izinkan", allow).build())
                .addAction(new Notification.Action.Builder(null, "Tolak", deny).build())
                .build();
        nm().notify(NOTE_PAIR, n);
    }
}
