package dev.olink.pad;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ComponentName;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.Bundle;
import android.os.PowerManager;
import android.provider.Settings;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.Switch;
import android.widget.TextView;

import org.json.JSONObject;

import java.io.File;

/** The QR, the connection state, the permissions and the three switches. */
public class MainActivity extends Activity implements SyncService.Listener {
    private TextView status;
    private ImageView qr;
    private TextView addr;
    private LinearLayout checks;
    private AlertDialog pairDialog;

    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        SyncService.start(this);
        setContentView(build());
    }

    @Override
    protected void onResume() {
        super.onResume();
        SyncService.listeners.add(this);
        String q = Native.currentQr();
        if (q != null) {
            try {
                onEvent(new JSONObject(q));
            } catch (Exception ignored) {
            }
        }
        try {
            onEvent(new JSONObject(Native.status()));
        } catch (Exception ignored) {
        }
        refreshChecks();
        SyncService svc = SyncService.instance;
        if (svc != null) svc.ensureLogAccess();
    }

    @Override
    protected void onPause() {
        SyncService.listeners.remove(this);
        super.onPause();
    }

    // ---- events --------------------------------------------------------------

    @Override
    public void onEvent(JSONObject ev) {
        switch (ev.optString("t")) {
            case "qr":
                qr.setImageBitmap(qrBitmap(ev.optInt("size"), ev.optString("bits")));
                addr.setText("Alamat Pad: " + ev.optString("addr"));
                break;
            case "status":
                if (ev.optBoolean("connected")) {
                    String p = ev.optString("phone");
                    status.setText("● Terhubung ke " + (p.isEmpty() ? "HP" : p));
                    status.setTextColor(0xFF1E9E5A);
                } else {
                    status.setText("○ Menunggu HP");
                    status.setTextColor(0xFF8A8F98);
                }
                break;
            case "net":
                if (!ev.optBoolean("up")) addr.setText("Belum ada Wi-Fi. Sambungkan Pad ke Wi-Fi yang sama dengan HP.");
                break;
            case "pair":
                askPair(ev.optInt("id"), ev.optString("name"), ev.optString("model"));
                break;
            case "pair_done":
                if (pairDialog != null) pairDialog.dismiss();
                break;
            default:
                break;
        }
    }

    private void askPair(int id, String name, String model) {
        if (pairDialog != null) pairDialog.dismiss();
        pairDialog = new AlertDialog.Builder(this)
                .setTitle("Izinkan " + name + " terhubung?")
                .setMessage("Model " + model + ". Izinkan hanya jika Anda baru saja memindai QR ini dari HP tersebut.")
                .setPositiveButton("Izinkan", (d, w) -> answer(id, true))
                .setNegativeButton("Tolak", (d, w) -> answer(id, false))
                .setCancelable(false)
                .show();
    }

    private void answer(int id, boolean allow) {
        SyncService s = SyncService.instance;
        if (s != null) s.answerPair(id, allow);
        else Native.answerPair(id, allow);
    }

    // ---- layout ----------------------------------------------------------------

    private int dp(float v) {
        return (int) TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics());
    }

    private TextView text(String s, float sp, boolean bold) {
        TextView t = new TextView(this);
        t.setText(s);
        t.setTextSize(sp);
        if (bold) t.setTypeface(Typeface.DEFAULT_BOLD);
        t.setPadding(0, dp(4), 0, dp(4));
        return t;
    }

    private View build() {
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(28), dp(28), dp(28), dp(28));

        root.addView(text("O-link Pad", 28, true));
        status = text("○ Menunggu HP", 18, false);
        root.addView(status);

        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setPadding(0, dp(16), 0, dp(16));

        LinearLayout qrCol = new LinearLayout(this);
        qrCol.setOrientation(LinearLayout.VERTICAL);
        qrCol.setGravity(Gravity.CENTER_HORIZONTAL);
        qr = new ImageView(this);
        qr.setBackgroundColor(Color.WHITE);
        qr.setPadding(dp(12), dp(12), dp(12), dp(12));
        qrCol.addView(qr, new LinearLayout.LayoutParams(dp(300), dp(300)));
        addr = text("Menyiapkan…", 13, false);
        qrCol.addView(addr);
        row.addView(qrCol);

        LinearLayout how = new LinearLayout(this);
        how.setOrientation(LinearLayout.VERTICAL);
        how.setPadding(dp(24), 0, 0, 0);
        how.addView(text("Cara menghubungkan HP Oppo", 18, true));
        how.addView(text("1. Pastikan HP dan Pad memakai Wi-Fi yang sama.\n"
                + "2. Di HP: Setelan → Koneksi & berbagi (Connection & sharing) → Hubungkan ke PC "
                + "(atau Koneksi perangkat → PC).\n"
                + "3. Pindai QR di sebelah kiri dengan HP.\n"
                + "4. Di Pad, ketuk Izinkan.\n\n"
                + "Sesudah itu HP tersambung lagi sendiri. Yang Anda salin di HP muncul di clipboard Pad, "
                + "dan sebaliknya.", 15, false));
        row.addView(how, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        root.addView(row);

        root.addView(text("Pengaturan", 18, true));
        root.addView(toggle("Sinkronkan clipboard", "share", Prefs.share(this)));
        root.addView(toggle("Kirim otomatis yang disalin di Pad", "auto_send", Prefs.autoSend(this)));
        root.addView(toggle("Jaga koneksi saat layar mati (Wi-Fi dan CPU tetap aktif)", "keep_awake", Prefs.keepAwake(this)));

        root.addView(text("Izin dan daya tahan", 18, true));
        checks = new LinearLayout(this);
        checks.setOrientation(LinearLayout.VERTICAL);
        root.addView(checks);

        Button forget = new Button(this);
        forget.setText("Lupakan HP yang sudah dipasangkan");
        forget.setOnClickListener(v -> new AlertDialog.Builder(this)
                .setMessage("Hapus pairing? HP harus memindai QR lagi.")
                .setPositiveButton("Hapus", (d, w) -> forgetPhones())
                .setNegativeButton("Batal", null)
                .show());
        root.addView(forget);

        ScrollView sv = new ScrollView(this);
        sv.addView(root);
        return sv;
    }

    private Switch toggle(String label, String key, boolean on) {
        Switch s = new Switch(this);
        s.setText(label);
        s.setTextSize(15);
        s.setChecked(on);
        s.setPadding(0, dp(8), 0, dp(8));
        s.setOnCheckedChangeListener((v, c) -> {
            Prefs.set(this, key, c);
            SyncService svc = SyncService.instance;
            if (svc != null && key.equals("keep_awake")) svc.applyLocks();
        });
        return s;
    }

    private void forgetPhones() {
        File[] files = new File(getFilesDir(), "pairings").listFiles();
        if (files != null) for (File f : files) f.delete();
    }

    // ---- permissions -----------------------------------------------------------

    private void refreshChecks() {
        checks.removeAllViews();
        PowerManager pm = (PowerManager) getSystemService(POWER_SERVICE);
        String pkg = getPackageName();

        check("Notifikasi (agar layanan tetap berjalan dan permintaan pairing muncul)",
                checkSelfPermission("android.permission.POST_NOTIFICATIONS") == PackageManager.PERMISSION_GRANTED,
                () -> requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, 1));
        check("Baterai: tanpa optimasi",
                pm.isIgnoringBatteryOptimizations(pkg),
                () -> open(new Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:" + pkg))));
        check("Tampil di atas aplikasi lain (untuk membaca yang disalin di Pad)",
                Settings.canDrawOverlays(this),
                () -> open(new Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION, Uri.parse("package:" + pkg))));
        check("Deteksi salinan di Pad (izin baca log, diberikan lewat adb)",
                checkSelfPermission("android.permission.READ_LOGS") == PackageManager.PERMISSION_GRANTED,
                () -> new AlertDialog.Builder(this)
                        .setMessage("Izin ini hanya bisa diberikan dari komputer:\n\nadb shell pm grant " + pkg
                                + " android.permission.READ_LOGS\n\nTanpa izin ini, kirim dari Pad ke HP lewat tombol di notifikasi.")
                        .setPositiveButton("OK", null).show());
        action("HyperOS: Mulai otomatis (Autostart)", () -> {
            Intent i = new Intent().setComponent(new ComponentName("com.miui.securitycenter",
                    "com.miui.permcenter.autostart.AutoStartManagementActivity"));
            open(i);
        });
        action("HyperOS: Penghemat baterai → Tanpa batasan", () -> {
            Intent i = new Intent().setComponent(new ComponentName("com.miui.powerkeeper",
                    "com.miui.powerkeeper.ui.HiddenAppsConfigActivity"))
                    .putExtra("package_name", pkg)
                    .putExtra("package_label", "O-link Pad");
            open(i);
        });
        action("Info aplikasi (izin lain)", () -> open(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:" + pkg))));
    }

    private void check(String label, boolean ok, Runnable fix) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        TextView t = text((ok ? "✓  " : "✗  ") + label, 15, false);
        t.setTextColor(ok ? 0xFF1E9E5A : 0xFFD0453A);
        row.addView(t, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        if (!ok) {
            Button b = new Button(this);
            b.setText("Atur");
            b.setOnClickListener(v -> fix.run());
            row.addView(b);
        }
        checks.addView(row);
    }

    private void action(String label, Runnable run) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.addView(text("•  " + label, 15, false), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        Button b = new Button(this);
        b.setText("Buka");
        b.setOnClickListener(v -> run.run());
        row.addView(b);
        checks.addView(row);
    }

    private void open(Intent i) {
        try {
            startActivity(i);
        } catch (Exception e) {
            try {
                startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:" + getPackageName())));
            } catch (Exception ignored) {
            }
        }
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] p, int[] r) {
        refreshChecks();
    }

    // ---- QR ------------------------------------------------------------------------

    private static Bitmap qrBitmap(int size, String bits) {
        int quiet = 4, scale = 8, n = size + quiet * 2;
        Bitmap bm = Bitmap.createBitmap(n * scale, n * scale, Bitmap.Config.ARGB_8888);
        bm.eraseColor(Color.WHITE);
        for (int y = 0; y < size; y++) {
            for (int x = 0; x < size; x++) {
                int i = y * size + x;
                if (i < bits.length() && bits.charAt(i) == '1') {
                    for (int dy = 0; dy < scale; dy++)
                        for (int dx = 0; dx < scale; dx++)
                            bm.setPixel((x + quiet) * scale + dx, (y + quiet) * scale + dy, Color.BLACK);
                }
            }
        }
        return bm;
    }
}
