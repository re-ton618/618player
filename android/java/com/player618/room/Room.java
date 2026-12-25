package com.player618.room;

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
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.util.Log;

/**
 * The system's side of a room this player hosts or is in: the foreground
 * service that keeps the process and its connections to the others going
 * while another app is in front and nothing sounds, and the notification
 * that says the room is open, and leaves it.
 *
 * <p>Rust tells it how the room stands ({@link #update}, {@link #clear}) from
 * the engine's thread; the notification's button goes back through
 * {@link #command}, which Rust registers. Everything here runs on the main
 * thread.
 */
public final class Room {
    private static final String TAG = "618player";
    // What {@link #command} says; Rust's `platform::room_shade::Said`.
    private static final int LEAVE = 1;
    /** The app's activity went for good, and its engine goes with it. */
    private static final int GONE = 2;

    static final String ACTION_LEAVE = "com.player618.room.LEAVE";
    private static final String CHANNEL = "room";
    private static final int NOTIFICATION = 622;
    private static final String ACTIVITY = "com.longbridge.nsh.AppActivity";

    private static final Handler MAIN = new Handler(Looper.getMainLooper());

    private static Application app;
    /** How the room stands, as Rust last told it; null: there is none. */
    private static State state;
    private static Service service;
    /** The app's activity went away: what its engine still says is not shown. */
    private static boolean closed;
    private static PowerManager.WakeLock awake;

    private Room() {}

    private static final class State {
        final String title;
        final String text;
        /** What the button that leaves the room says. */
        final String leave;

        State(String title, String text, String leave) {
            this.title = title;
            this.text = text;
            this.leave = leave;
        }
    }

    /** Into Rust. Registered by Rust as it first calls in. */
    private static native void command(int code);

    private static boolean send(int code) {
        try {
            command(code);
            return true;
        } catch (UnsatisfiedLinkError e) {
            // A process the system started for the button alone: there is no room.
            return false;
        }
    }

    /** Rust's: this player opens, hosts, asks to be let into or is in a room. Any thread. */
    public static void update(Context context, String title, String text, String leave) {
        Application application = (Application) context.getApplicationContext();
        MAIN.post(() -> {
            if (closed) return;
            init(application);
            boolean begins = state == null;
            state = new State(title, text, leave);
            if (begins) begin();
            else manager().notify(NOTIFICATION, notification());
        });
    }

    /** Rust's: it is in no room any more. Any thread. */
    public static void clear(Context context) {
        MAIN.post(Room::end);
    }

    private static void init(Application application) {
        if (app != null) return;
        app = application;
        NotificationChannel channel = new NotificationChannel(CHANNEL, "Rooms",
                NotificationManager.IMPORTANCE_LOW);
        channel.setDescription("That a room is open, and who is in it");
        channel.setShowBadge(false);
        manager().createNotificationChannel(channel);

        app.registerActivityLifecycleCallbacks(new Application.ActivityLifecycleCallbacks() {
            @Override public void onActivityCreated(Activity a, Bundle state) {
                if (ACTIVITY.equals(a.getClass().getName())) closed = false;
            }
            @Override public void onActivityDestroyed(Activity a) {
                if (ACTIVITY.equals(a.getClass().getName()) && !a.isChangingConfigurations()) close();
            }
            @Override public void onActivityStarted(Activity a) {}
            @Override public void onActivityResumed(Activity a) {
                // Refused while the app was in the background, the service may start now.
                if (Room.state != null && service == null) begin();
            }
            @Override public void onActivityPaused(Activity a) {}
            @Override public void onActivityStopped(Activity a) {}
            @Override public void onActivitySaveInstanceState(Activity a, Bundle state) {}
        });
    }

    /**
     * Starts the service, as the user opens a room or asks to be let into
     * one: the app is in front then, and Android 12+ starts none later.
     */
    private static void begin() {
        try {
            // The service shows the notification as it starts ({@link #attach}).
            app.startForegroundService(new Intent(app, RoomService.class));
        } catch (RuntimeException e) {
            // The room lasts for as long as Android lets the app run.
            Log.w(TAG, "room service not started", e);
            manager().notify(NOTIFICATION, notification());
        }
    }

    /** The service started: it is to be foreground at once, whatever it is for by now. */
    static void attach(Service s) {
        if (app == null) init(s.getApplication());
        service = s;
        Notification notification = state != null ? notification() : builder().build();
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                // The players of the others, over the network. Unlike a data
                // sync, which Android 15+ ends after six hours, it may last.
                s.startForeground(NOTIFICATION, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
            } else {
                s.startForeground(NOTIFICATION, notification);
            }
        } catch (RuntimeException e) {
            Log.w(TAG, "room service not foreground", e);
        }
        // Left before the service was there.
        if (state == null) end();
        else keepAwake();
    }

    static void detach(Service s) {
        if (service == s) service = null;
    }

    /** The notification's button, which is of the room or left by a process that is gone. */
    static void leavePressed(Service s) {
        if (app == null) init(s.getApplication());
        service = s;
        if (state == null || !send(LEAVE)) end();
    }

    /** The app was swiped away from the recent apps. */
    static void taskRemoved() {
        close();
    }

    /** The app's UI is gone for good: the others are told, and the notification goes. */
    private static void close() {
        if (closed) return;
        closed = true;
        if (state != null) send(GONE);
        end();
    }

    private static void end() {
        state = null;
        if (awake != null && awake.isHeld()) awake.release();
        if (service != null) {
            service.stopForeground(Service.STOP_FOREGROUND_REMOVE);
            service.stopSelf();
            service = null;
        }
        if (app != null) manager().cancel(NOTIFICATION);
    }

    /**
     * With the screen off the processor sleeps, and with it the word this
     * player owes the others every few seconds: they would take it for gone.
     * Held for as long as the room is there, and the service with it.
     */
    private static void keepAwake() {
        if (awake == null) {
            PowerManager power = (PowerManager) app.getSystemService(Context.POWER_SERVICE);
            awake = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "618player:room");
            awake.setReferenceCounted(false);
        }
        if (!awake.isHeld()) awake.acquire();
    }

    private static Notification notification() {
        PendingIntent leave = PendingIntent.getService(app, 0,
                new Intent(app, RoomService.class).setAction(ACTION_LEAVE),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        return builder()
                .setContentTitle(state.title)
                .setContentText(state.text)
                .setStyle(new Notification.BigTextStyle().bigText(state.text))
                .addAction(new Notification.Action.Builder(
                        Icon.createWithResource(app, android.R.drawable.ic_menu_close_clear_cancel), state.leave, leave)
                        .build())
                .build();
    }

    private static Notification.Builder builder() {
        Notification.Builder builder = new Notification.Builder(app, CHANNEL)
                .setSmallIcon(android.R.drawable.ic_menu_share)
                .setCategory(Notification.CATEGORY_SERVICE)
                .setShowWhen(false)
                .setOnlyAlertOnce(true)
                .setOngoing(true);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        }
        Intent launch = app.getPackageManager().getLaunchIntentForPackage(app.getPackageName());
        if (launch != null) {
            launch.setPackage(null);
            launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED);
            builder.setContentIntent(PendingIntent.getActivity(app, 3, launch,
                    PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT));
        }
        return builder;
    }

    private static NotificationManager manager() {
        return (NotificationManager) app.getSystemService(Context.NOTIFICATION_SERVICE);
    }
}
