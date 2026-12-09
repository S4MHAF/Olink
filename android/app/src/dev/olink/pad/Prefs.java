package dev.olink.pad;

import android.content.Context;
import android.content.SharedPreferences;
import android.provider.Settings;

import java.security.SecureRandom;

/** The app's few settings. */
final class Prefs {
    private Prefs() {}

    static SharedPreferences of(Context c) {
        return c.getSharedPreferences("olink", Context.MODE_PRIVATE);
    }

    /** Sync the clipboard at all (both directions). */
    static boolean share(Context c) {
        return of(c).getBoolean("share", true);
    }

    /** Send what is copied on the tablet without being asked. */
    static boolean autoSend(Context c) {
        return of(c).getBoolean("auto_send", true);
    }

    /** Keep the CPU awake so the phone is never kept waiting. */
    static boolean keepAwake(Context c) {
        return of(c).getBoolean("keep_awake", true);
    }

    static void set(Context c, String key, boolean v) {
        of(c).edit().putBoolean(key, v).apply();
    }

    /** This tablet's id for the phone: 12 hex digits, made once. */
    static String pcId(Context c) {
        SharedPreferences p = of(c);
        String id = p.getString("pc_id", null);
        if (id == null) {
            byte[] b = new byte[6];
            new SecureRandom().nextBytes(b);
            StringBuilder s = new StringBuilder();
            for (byte x : b) s.append(String.format("%02X", x));
            id = s.toString();
            p.edit().putString("pc_id", id).apply();
        }
        return id;
    }

    /** The name the phone shows: the tablet's own device name. */
    static String name(Context c) {
        String n = Settings.Global.getString(c.getContentResolver(), "device_name");
        if (n == null || n.trim().isEmpty()) n = android.os.Build.MODEL;
        n = n.replaceAll("[\\p{Cntrl}]", "").trim();
        return n.length() > 40 ? n.substring(0, 40) : n;
    }
}
