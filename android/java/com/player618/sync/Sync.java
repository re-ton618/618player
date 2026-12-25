package com.player618.sync;

import android.app.Activity;
import android.app.Application;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.graphics.drawable.Icon;
import android.media.MediaScannerConnection;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.util.Log;

/**
 * The system's side of a sync with another device: the foreground service
 * that keeps the process and its network going with the screen off, the
 * notification that shows how far it is, and the word to the system about the
 * songs that came.
 *
 * <p>Rust tells it how it stands ({@link #update}, {@link #clear},
 * {@link #done}) from the engine's thread; the notification's Stop goes back
 * through {@link #stop}, which Rust registers. Everything here runs on the
 * main thread.
 */
public final class Sync {
    private static final String TAG = "618player";
    static final String ACTION_STOP = "com.player618.sync.STOP";
    private static final String CHANNEL = "sync";
    private static final int NOTIFICATION = 620;
    private static final String ACTIVITY = "com.longbridge.nsh.AppActivity";
    /** What came of it: apart, as the service takes its own away with it. */
    private static final int OVER = 621;
    /** The system drops what is shown more often than it likes. */
    private static final long SHOW_EVERY_MS = 1_000;
    /**
     * How long the phone is kept awake after the last word from Rust: while
     * songs move there is one every moment, and a sync that waits for its
     * user on the other device does not cost the battery.
     */
    private static final long AWAKE_MS = 10 * 60_000;

    private static final Handler MAIN = new Handler(Looper.getMainLooper());

    private static Context app;
    /** How the sync stands, as Rust last told it; null: there is none. */
    private static State state;
    private static Service service;
    private static long shownAt;
    private static boolean due;
    /** The app's activity went away: what its engine still says is not shown. */
    private static boolean closed;
    /** The system let no service start: the app was in the background. */
    private static boolean refused;
    private static PowerManager.WakeLock awake;
    private static WifiManager.WifiLock wifi;

    private Sync() {}

    private static final class State {
        final String title;
        final String text;
        /** Thousandths of it that are done; -1: not known. */
        final int permille;

        State(String title, String text, int permille) {
            this.title = title;
            this.text = text;
            this.permille = permille;
        }
    }

    /** Into Rust: the user stops the sync. Registered by Rust as it first calls in. */
    private static native void stop();

    /** Rust's: a sync is under way, and how far it is. Any thread. */
    public static void update(Context context, String title, String text, int permille) {
        Context application = context.getApplicationContext();
        MAIN.post(() -> {
            if (closed) return;
            init(application);
            boolean begins = state == null;
            state = new State(title, text, permille);
            keepAwake();
            if (begins) begin();
            else show();
        });
    }

    /** Rust's: there is no sync any more. Any thread. */
    public static void clear(Context context) {
        MAIN.post(Sync::end);
    }

    /** Rust's: what came of a sync, for a user who is not looking at the app. Any thread. */
    public static void done(Context context, String title, String text) {
        Context application = context.getApplicationContext();
        MAIN.post(() -> {
            if (closed) return;
            init(application);
            manager().notify(OVER, builder(android.R.drawable.stat_sys_download_done)
                    .setContentTitle(title)
                    .setContentText(text)
                    .setStyle(new Notification.BigTextStyle().bigText(text))
                    .setAutoCancel(true)
                    .build());
        });
    }

    /** Rust's: the user looks at the app, which shows what came of the last sync. Any thread. */
    public static void seen(Context context) {
        Context application = context.getApplicationContext();
        MAIN.post(() -> {
            init(application);
            manager().cancel(OVER);
            // One of a process that is no more, and of its sync.
            if (state == null) manager().cancel(NOTIFICATION);
        });
    }

    /**
     * Rust's: these files are new. Other apps, and this one after it is
     * installed again, know of songs only by the system's index, which looks
     * by itself only now and then. Any thread.
     */
    public static void index(Context context, String[] paths) {
        MediaScannerConnection.scanFile(context.getApplicationContext(), paths, null, (path, uri) -> {
            if (uri == null) Log.w(TAG, "a song that came is not in the system's index");
        });
    }

    private static void init(Context application) {
        if (app != null) return;
        app = application;
        NotificationChannel channel = new NotificationChannel(CHANNEL, "Sync",
                NotificationManager.IMPORTANCE_LOW);
        channel.setDescription("How far a sync with another device is, and what came of it");
        channel.setShowBadge(false);
        manager().createNotificationChannel(channel);

        ((Application) app).registerActivityLifecycleCallbacks(new Application.ActivityLifecycleCallbacks() {
            @Override public void onActivityDestroyed(Activity a) {
                // The app's activity going for good takes its engine with it, and the sync.
                if (ACTIVITY.equals(a.getClass().getName()) && !a.isChangingConfigurations()) close();
            }
            @Override public void onActivityCreated(Activity a, Bundle state) {
                if (ACTIVITY.equals(a.getClass().getName())) closed = false;
            }
            @Override public void onActivityStarted(Activity a) {}
            @Override public void onActivityResumed(Activity a) {
                // In front the system lets it start what it refused before.
                if (refused && state != null) begin();
            }
            @Override public void onActivityPaused(Activity a) {}
            @Override public void onActivityStopped(Activity a) {}
            @Override public void onActivitySaveInstanceState(Activity a, Bundle state) {}
        });
    }

    private static void begin() {
        refused = false;
        manager().cancel(OVER);
        try {
            // The service shows the notification as it starts ({@link #attach}).
            app.startForegroundService(new Intent(app, SyncService.class));
        } catch (RuntimeException e) {
            // Android 12+: not from the background. It goes on for as long as the app is let,
            // and is tried again once the app is in front.
            refused = true;
            Log.w(TAG, "sync service not started", e);
            manager().notify(NOTIFICATION, notification());
        }
    }

    /** The service started: it is to be foreground at once, whatever it is for by now. */
    static void attach(Service s) {
        if (app == null) init(s.getApplicationContext());
        service = s;
        Notification notification = state != null
                ? notification()
                : builder(android.R.drawable.stat_notify_sync).build();
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                s.startForeground(NOTIFICATION, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
            } else {
                s.startForeground(NOTIFICATION, notification);
            }
        } catch (RuntimeException e) {
            Log.w(TAG, "sync service not foreground", e);
        }
        // Over before the service was there.
        if (state == null) end();
    }

    static void detach(Service s) {
        if (service == s) service = null;
    }

    /** The notification's Stop, which starts {@code s} if it does not run. */
    static void stopPressed(Service s) {
        if (state != null) {
            stop();
            return;
        }
        // The notification outlived its sync, and maybe its process: this one
        // is there for the button alone.
        init(s.getApplicationContext());
        service = s;
        end();
    }

    /** The app was swiped away from the recent apps, and its engine with it. */
    static void taskRemoved() {
        close();
    }

    /** The app's UI is gone for good, and its engine with it: whatever it still says comes too late. */
    private static void close() {
        closed = true;
        end();
    }

    /** Shows how it stands, now or in a moment. */
    private static void show() {
        if (due) return;
        long wait = shownAt + SHOW_EVERY_MS - SystemClock.uptimeMillis();
        if (wait > 0) {
            due = true;
            MAIN.postDelayed(() -> {
                due = false;
                show();
            }, wait);
            return;
        }
        if (state != null) manager().notify(NOTIFICATION, notification());
    }

    private static void end() {
        state = null;
        refused = false;
        if (awake != null && awake.isHeld()) awake.release();
        if (wifi != null && wifi.isHeld()) wifi.release();
        if (service != null) {
            service.stopForeground(Service.STOP_FOREGROUND_REMOVE);
            service.stopSelf();
            service = null;
        }
        if (app != null) manager().cancel(NOTIFICATION);
    }

    private static void keepAwake() {
        if (awake == null) {
            PowerManager power = (PowerManager) app.getSystemService(Context.POWER_SERVICE);
            awake = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "618player:sync");
            awake.setReferenceCounted(false);
        }
        awake.acquire(AWAKE_MS);
        if (wifi == null) {
            WifiManager manager = (WifiManager) app.getSystemService(Context.WIFI_SERVICE);
            if (manager == null) return;
            // Since Android 14 it does something only with the screen on: slower then, but it goes on.
            wifi = manager.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "618player:sync");
            wifi.setReferenceCounted(false);
        }
        if (!wifi.isHeld()) wifi.acquire();
    }

    private static Notification notification() {
        shownAt = SystemClock.uptimeMillis();
        PendingIntent stop = PendingIntent.getService(app, 0,
                new Intent(app, SyncService.class).setAction(ACTION_STOP),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification.Builder builder = builder(android.R.drawable.stat_notify_sync)
                .setContentTitle(state.title)
                .setContentText(state.text)
                .setCategory(Notification.CATEGORY_PROGRESS)
                .setProgress(1000, Math.max(0, state.permille), state.permille < 0)
                .setOngoing(true)
                .addAction(new Notification.Action.Builder(
                        Icon.createWithResource(app, android.R.drawable.ic_menu_close_clear_cancel), "Stop", stop)
                        .build());
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        }
        return builder.build();
    }

    private static Notification.Builder builder(int icon) {
        Notification.Builder builder = new Notification.Builder(app, CHANNEL)
                .setSmallIcon(icon)
                .setShowWhen(false)
                .setOnlyAlertOnce(true);
        Intent launch = app.getPackageManager().getLaunchIntentForPackage(app.getPackageName());
        if (launch != null) {
            launch.setPackage(null);
            launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED);
            builder.setContentIntent(PendingIntent.getActivity(app, 2, launch,
                    PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT));
        }
        return builder;
    }

    private static NotificationManager manager() {
        return (NotificationManager) app.getSystemService(Context.NOTIFICATION_SERVICE);
    }
}
