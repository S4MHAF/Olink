package dev.olink.pad;

/** The Rust core (android/core): the phone server and clipboard protocol. */
final class Native {
    static {
        System.loadLibrary("olinkpad");
    }

    private Native() {}

    /** Start the server once per process; later calls do nothing. */
    static native void start(String dataDir, String name, String pcId);

    /** Next event as JSON, or null after the timeout. */
    static native String nextEvent(long timeoutMs);

    /** Latest QR event (JSON), or null before the network is up. */
    static native String currentQr();

    /** {"connected": bool, "phone": name}. */
    static native String status();

    /** Tablet clipboard → phone. False when no phone is connected. */
    static native boolean sendClip(String text);

    static native void answerPair(int id, boolean allow);
}
