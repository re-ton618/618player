package com.player618.update;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.os.SystemClock;
import android.util.Log;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * The app's own updates: downloads the APK the release's signed manifest
 * names (Rust checked the manifest: `platform::android::updates`), checks it
 * against the manifest's size and SHA-256, and hands it to the system's
 * installer, which asks the user to confirm (and, the first time, to let the
 * app install apps).
 *
 * <p>The APK is kept as {@code <cache>/updates/<sha256>.apk} once checked, and
 * as {@code <sha256>.apk.part} while it arrives: a download that stopped goes
 * on from there. {@link UpdateFiles} serves it to the installer.
 */
public final class Updater {
    private static final String TAG = "618player";
    static final String APK = "application/vnd.android.package-archive";
    private static final String DIR = "updates";
    private static final String CHANNEL = "updates";
    private static final int NOTIFICATION = 619;
    private static final int TIMEOUT_MS = 30_000;
    private static final long PROGRESS_EVERY_MS = 250;
    private static final Pattern SHA256 = Pattern.compile("[0-9a-f]{64}");
    private static final Pattern CONTENT_RANGE = Pattern.compile("bytes (\\d+)-\\d+/(\\d+|\\*)");

    private Updater() {}

    /** Into Rust: the bytes so far and all of them (-1: not known). Registered by Rust. */
    private static native void progress(long received, long total);

    /**
     * Rust's, on a thread of its own, blocking until it is done: downloads
     * {@code url} unless it is here already, and checks it is {@code size}
     * bytes (-1: any) with this SHA-256. The notification shows how far it is,
     * then that it is ready (a tap installs it) or that it failed. One at a
     * time: a second waits, then finds the first one's APK.
     *
     * @return null once the APK is here and checked, else why not
     */
    public static synchronized String download(Context context, String url, String sha256, long size,
            String title) {
        Context app = context.getApplicationContext();
        try {
            File apk = file(app, sha256);
            if (!apk.isFile()) {
                File part = new File(apk.getPath() + ".part");
                fetch(app, url, part, size, title);
                if (size >= 0 && part.length() != size) {
                    long got = part.length();
                    delete(part);
                    throw new IOException(got + " bytes arrived, the release says " + size);
                }
                String actual = sha256(part);
                if (!actual.equals(sha256)) {
                    delete(part);
                    throw new IOException("the download's SHA-256 is " + actual + ", the release's " + sha256);
                }
                if (!part.renameTo(apk)) throw new IOException("cannot keep " + apk);
            }
            notify(app, builder(app, android.R.drawable.stat_sys_download_done)
                    .setContentTitle(title + " is ready to install")
                    .setContentText("Tap to install")
                    .setContentIntent(PendingIntent.getActivity(app, 0, installer(app, sha256),
                            PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT))
                    .setAutoCancel(true));
            return null;
        } catch (IOException | RuntimeException e) {
            Log.w(TAG, "update not downloaded", e);
            notify(app, builder(app, android.R.drawable.stat_notify_error)
                    .setContentTitle(title + " was not downloaded")
                    .setContentText("Try again in Settings > About: it goes on from where it stopped")
                    .setContentIntent(openApp(app))
                    .setAutoCancel(true));
            String why = e.getMessage();
            return why != null ? why : e.toString();
        }
    }

    /** Rust's: whether the APK with this SHA-256 is here, checked. */
    public static boolean downloaded(Context context, String sha256) {
        return file(context.getApplicationContext(), sha256).isFile();
    }

    /**
     * Rust's: hands the checked APK to the system's installer, which asks the
     * user, installs it over this app and offers to open the new version.
     *
     * @return null once the installer shows, else why it did not
     */
    public static String install(Context context, String sha256) {
        Context app = context.getApplicationContext();
        try {
            if (!file(app, sha256).isFile()) return "the update is no longer downloaded";
            manager(app).cancel(NOTIFICATION);
            app.startActivity(installer(app, sha256));
            return null;
        } catch (RuntimeException e) {
            Log.w(TAG, "installer not shown", e);
            String why = e.getMessage();
            return why != null ? why : e.toString();
        }
    }

    /** Rust's: removes every download but {@code keep}'s (null: all of them). */
    public static void clean(Context context, String keep) {
        File[] files = dir(context.getApplicationContext()).listFiles();
        if (files == null) return;
        for (File file : files) {
            if (keep == null || !file.getName().startsWith(keep + ".apk")) delete(file);
        }
    }

    static File dir(Context context) {
        return new File(context.getCacheDir(), DIR);
    }

    /** Where the APK with this SHA-256 is kept once checked. */
    private static File file(Context app, String sha256) {
        if (sha256 == null || !SHA256.matcher(sha256).matches()) {
            throw new IllegalArgumentException("not a SHA-256: " + sha256);
        }
        return new File(dir(app), sha256 + ".apk");
    }

    private static Intent installer(Context app, String sha256) {
        return new Intent(Intent.ACTION_VIEW)
                .setDataAndType(UpdateFiles.uri(app, sha256), APK)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_GRANT_READ_URI_PERMISSION);
    }

    /** Downloads into {@code part}, after what it holds when the server can send the rest. */
    private static void fetch(Context app, String url, File part, long size, String title) throws IOException {
        File parent = part.getParentFile();
        if (parent != null && !parent.isDirectory() && !parent.mkdirs()) throw new IOException("cannot make " + parent);
        long from = part.length();
        if (size >= 0 && from > size) {
            delete(part);
            from = 0;
        }
        HttpURLConnection connection = (HttpURLConnection) new URL(url).openConnection();
        try {
            connection.setConnectTimeout(TIMEOUT_MS);
            connection.setReadTimeout(TIMEOUT_MS);
            // The bytes as the manifest hashed them, so a range starts where the file stopped.
            connection.setRequestProperty("Accept-Encoding", "identity");
            if (from > 0) connection.setRequestProperty("Range", "bytes=" + from + "-");
            int status = connection.getResponseCode();
            if (status == 416 && from > 0) {
                // What is kept is not the start of this file: start again.
                connection.disconnect();
                delete(part);
                fetch(app, url, part, size, title);
                return;
            }
            if (status != HttpURLConnection.HTTP_OK && status != HttpURLConnection.HTTP_PARTIAL) {
                throw new IOException("the server answered HTTP " + status);
            }
            boolean resumed = status == HttpURLConnection.HTTP_PARTIAL;
            if (resumed && startOf(connection.getHeaderField("Content-Range")) != from) {
                delete(part);
                throw new IOException("the server sent another part of the file than asked");
            }
            if (!resumed) from = 0;
            long length = connection.getContentLengthLong();
            long total = size >= 0 ? size : length >= 0 ? from + length : -1;
            try (InputStream in = connection.getInputStream();
                 OutputStream out = new FileOutputStream(part, resumed)) {
                byte[] buffer = new byte[64 * 1024];
                long received = from;
                long told = 0;
                tell(app, title, received, total);
                for (int read; (read = in.read(buffer)) != -1; ) {
                    out.write(buffer, 0, read);
                    received += read;
                    if (size >= 0 && received > size) {
                        throw new IOException("more than the " + size + " bytes the release says");
                    }
                    long now = SystemClock.elapsedRealtime();
                    if (now - told >= PROGRESS_EVERY_MS) {
                        told = now;
                        tell(app, title, received, total);
                    }
                }
                tell(app, title, received, total);
            }
        } finally {
            connection.disconnect();
        }
    }

    /** The first byte a {@code Content-Range} says it holds; -1 without one. */
    private static long startOf(String range) {
        if (range == null) return -1;
        Matcher matcher = CONTENT_RANGE.matcher(range.trim());
        return matcher.matches() ? Long.parseLong(matcher.group(1)) : -1;
    }

    /** How far it is: to Rust, and in the notification. */
    private static void tell(Context app, String title, long received, long total) {
        try {
            progress(received, total);
        } catch (UnsatisfiedLinkError e) {
            // Rust registers it before it asks for a download: nothing to tell otherwise.
        }
        Notification.Builder builder = builder(app, android.R.drawable.stat_sys_download)
                .setContentTitle("Downloading " + title)
                .setCategory(Notification.CATEGORY_PROGRESS)
                .setContentIntent(openApp(app))
                .setOngoing(true);
        if (total > 0) {
            int permille = (int) Math.min(1000, received * 1000 / total);
            builder.setProgress(1000, permille, false).setContentText(permille / 10 + "%");
        } else {
            builder.setProgress(0, 0, true);
        }
        notify(app, builder);
    }

    private static String sha256(File file) throws IOException {
        MessageDigest digest;
        try {
            digest = MessageDigest.getInstance("SHA-256");
        } catch (NoSuchAlgorithmException e) {
            throw new IOException(e);
        }
        try (InputStream in = new FileInputStream(file)) {
            byte[] buffer = new byte[64 * 1024];
            for (int read; (read = in.read(buffer)) != -1; ) digest.update(buffer, 0, read);
        }
        StringBuilder hex = new StringBuilder(64);
        for (byte b : digest.digest()) hex.append(String.format("%02x", b));
        return hex.toString();
    }

    private static void delete(File file) {
        if (file.exists() && !file.delete()) Log.w(TAG, "cannot delete " + file);
    }

    private static Notification.Builder builder(Context app, int icon) {
        return new Notification.Builder(app, CHANNEL)
                .setSmallIcon(icon)
                .setShowWhen(false)
                .setOnlyAlertOnce(true);
    }

    private static void notify(Context app, Notification.Builder builder) {
        NotificationManager manager = manager(app);
        if (manager.getNotificationChannel(CHANNEL) == null) {
            NotificationChannel channel = new NotificationChannel(CHANNEL, "Updates",
                    NotificationManager.IMPORTANCE_LOW);
            channel.setDescription("A new version of the app as it downloads");
            channel.setShowBadge(false);
            manager.createNotificationChannel(channel);
        }
        manager.notify(NOTIFICATION, builder.build());
    }

    private static PendingIntent openApp(Context app) {
        Intent launch = app.getPackageManager().getLaunchIntentForPackage(app.getPackageName());
        if (launch == null) return null;
        launch.setPackage(null);
        launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED);
        return PendingIntent.getActivity(app, 1, launch,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    private static NotificationManager manager(Context app) {
        return (NotificationManager) app.getSystemService(Context.NOTIFICATION_SERVICE);
    }
}
