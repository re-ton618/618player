package com.player618.room;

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
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.util.Log;

import com.player618.Screen;

/**
 * The system's side of a room this player hosts or is in: the foreground
 * service that keeps the process and its connections to the others going
 * while another app is in front and nothing sounds, and the notification
 * that says the room is open, and leaves it; and the one that pops up with
 * what waits for the user's answer.
 *
 * <p>Rust tells it how the room stands ({@link #update}, {@link #clear}) and
 * what is asked ({@link #ask}, {@link #unask}) from the engine's thread; the
 * notifications' buttons go back through {@link #command} and
 * {@link #answer}, which Rust registers. Everything here runs on the main
 * thread.
 */
public final class Room {
    private static final String TAG = "618player";
    // What {@link #command} says; Rust's `platform::room_shade::Said`.
    private static final int LEAVE = 1;
    /** The app's activity went for good, and its engine goes with it. */
    private static final int GONE = 2;

    static final String ACTION_LEAVE = "com.player618.room.LEAVE";
    static final String ACTION_ANSWER = "com.player618.room.ANSWER";
    private static final String SESSION = "session";
    private static final String WHO = "who";
    private static final String YES = "yes";
    private static final String CHANNEL = "room";
    /** What is asked: apart, as its importance is the channel's. */
    private static final String QUESTIONS = "room-questions";
    private static final int NOTIFICATION = 622;
    /** That a room was closed by itself: apart, as the service takes its own away with it. */
    private static final int OVER = 623;
    private static final int QUESTION = 624;
    /**
     * How long the phone is kept awake at most without another word: ten
     * minutes more than a host is alone in a silent room for before Rust
     * closes it ({@code room_shade::ALONE_FOR}). Renewed while it is not.
     */
    private static final long AWAKE_MS = 130 * 60_000;

    private static final Handler MAIN = new Handler(Looper.getMainLooper());

    private static Application app;
    /** How the room stands, as Rust last told it; null: there is none. */
    private static State state;
    /** What the user is asked; null: nothing. */
    private static Question question;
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
        /** Somebody else is there, or something plays. */
        final boolean busy;

        State(String title, String text, String leave, boolean busy) {
            this.title = title;
            this.text = text;
            this.leave = leave;
            this.busy = busy;
        }
    }

    private static final class Question {
        final long session;
        final long who;
        final String title;
        final String text;
        final String yes;
        final String no;

        Question(long session, long who, String title, String text, String yes, String no) {
            this.session = session;
            this.who = who;
            this.title = title;
            this.text = text;
            this.yes = yes;
            this.no = no;
        }
    }

    /** Into Rust. Registered by Rust as it first calls in. */
    private static native void command(int code);

    /** Into Rust, as {@link #command}: what was asked of {@code session} as {@code who} is answered. */
    private static native void answer(long session, long who, boolean yes);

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
    public static void update(Context context, String title, String text, String leave, boolean busy) {
        Application application = (Application) context.getApplicationContext();
        MAIN.post(() -> {
            if (closed) return;
            init(application);
            State before = state;
            state = new State(title, text, leave, busy);
            if (before == null) {
                begin();
                return;
            }
            manager().notify(NOTIFICATION, notification());
            if (before.busy != busy && service != null) keepAwake();
        });
    }

    /** Rust's: a room was closed by itself, for a user who is not looking at the app. Any thread. */
    public static void over(Context context, String title, String text) {
        Application application = (Application) context.getApplicationContext();
        MAIN.post(() -> {
            if (closed || Screen.inFront()) return;
            init(application);
            manager().notify(OVER, builder(CHANNEL)
                    .setContentTitle(title)
                    .setContentText(text)
                    .setStyle(new Notification.BigTextStyle().bigText(text))
                    .setAutoCancel(true)
                    .build());
        });
    }

    /** Rust's: the user is asked this, and nothing else any more. Any thread. */
    public static void ask(Context context, long session, long who, String title, String text, String yes, String no) {
        Application application = (Application) context.getApplicationContext();
        MAIN.post(() -> {
            if (closed) return;
            init(application);
            Question before = question;
            question = new Question(session, who, title, text, yes, no);
            // Another pops up as the first did.
            if (before != null && (before.session != session || before.who != who)) manager().cancel(QUESTION);
            if (!Screen.inFront()) showQuestion();
        });
    }

    /** Rust's: it is answered, or not asked any more. Any thread. */
    public static void unask() {
        MAIN.post(Room::endQuestion);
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
        NotificationChannel questions = new NotificationChannel(QUESTIONS, "Room questions",
                NotificationManager.IMPORTANCE_HIGH);
        questions.setDescription("Somebody asks to be let into your room, or you are asked to host one");
        // The app itself plays the sound of it, whether or not it is in front.
        questions.setSound(null, null);
        questions.enableVibration(true);
        manager().createNotificationChannel(questions);

        Screen.follow(app, new Screen.Follower() {
            @Override public void opened() {
                closed = false;
            }
            @Override public void closed() {
                close();
            }
            @Override public void resumed() {
                manager().cancel(OVER);
                // The app asks it itself.
                manager().cancel(QUESTION);
                // Refused while the app was in the background, the service may start now.
                if (state != null && service == null) begin();
            }
            @Override public void hidden() {
                if (question != null && !Screen.inFront()) showQuestion();
            }
        });
    }

    /**
     * Starts the service, as the user opens a room or asks to be let into
     * one: the app is in front then, and Android 12+ starts none later.
     */
    private static void begin() {
        manager().cancel(OVER);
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
        Notification notification = state != null ? notification() : builder(CHANNEL).build();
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

    /** The service is gone, by itself too: the phone is not kept awake without its notification. */
    static void detach(Service s) {
        if (service != s) return;
        service = null;
        letSleep();
    }

    /**
     * The notification's button, which is of the room or left by a process
     * that is gone. It starts {@code s} when it does not run, but not in the
     * foreground: with a room, that is still to be tried ({@link #begin}).
     */
    static void leavePressed(Service s) {
        if (app == null) init(s.getApplication());
        if (state != null && send(LEAVE)) return;
        service = s;
        end();
    }

    /** A button of what is asked, which is of the room or left by a process that is gone. */
    static void answerPressed(Service s, Intent intent) {
        if (app == null) init(s.getApplication());
        if (state != null) {
            try {
                answer(intent.getLongExtra(SESSION, 0), intent.getLongExtra(WHO, 0), intent.getBooleanExtra(YES, false));
            } catch (UnsatisfiedLinkError e) {
                Log.w(TAG, "nobody to answer", e);
            }
            // Started for the button alone.
            if (service == null) s.stopSelf();
            return;
        }
        service = s;
        end();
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

    private static void endQuestion() {
        question = null;
        if (app != null) manager().cancel(QUESTION);
    }

    private static void end() {
        state = null;
        endQuestion();
        letSleep();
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
     * Held for as long as the room is there, the service with it, and
     * somebody else or something that plays: a host alone gets it once.
     */
    private static void keepAwake() {
        if (awake == null) {
            PowerManager power = (PowerManager) app.getSystemService(Context.POWER_SERVICE);
            awake = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "618player:room");
            awake.setReferenceCounted(false);
        }
        awake.acquire(AWAKE_MS);
        MAIN.removeCallbacks(RENEW);
        if (state.busy) MAIN.postDelayed(RENEW, AWAKE_MS / 2);
    }

    private static final Runnable RENEW = () -> {
        if (state != null && service != null) keepAwake();
    };

    private static void letSleep() {
        MAIN.removeCallbacks(RENEW);
        if (awake != null && awake.isHeld()) awake.release();
    }

    private static Notification notification() {
        PendingIntent leave = PendingIntent.getService(app, 0,
                new Intent(app, RoomService.class).setAction(ACTION_LEAVE),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        return builder(CHANNEL)
                .setOngoing(true)
                .setContentTitle(state.title)
                .setContentText(state.text)
                .setStyle(new Notification.BigTextStyle().bigText(state.text))
                .addAction(new Notification.Action.Builder(
                        Icon.createWithResource(app, android.R.drawable.ic_menu_close_clear_cancel), state.leave, leave)
                        .build())
                .build();
    }

    private static void showQuestion() {
        manager().notify(QUESTION, builder(QUESTIONS)
                .setCategory(Notification.CATEGORY_SOCIAL)
                // Android would put it together with the room's own, and its answers away.
                .setGroup(QUESTIONS)
                .setContentTitle(question.title)
                .setContentText(question.text)
                .setStyle(new Notification.BigTextStyle().bigText(question.text))
                .addAction(answers(question.no, false, android.R.drawable.ic_menu_close_clear_cancel))
                .addAction(answers(question.yes, true, android.R.drawable.ic_menu_add))
                .build());
    }

    private static Notification.Action answers(String says, boolean yes, int icon) {
        PendingIntent pressed = PendingIntent.getService(app, yes ? 1 : 2,
                new Intent(app, RoomService.class)
                        .setAction(ACTION_ANSWER)
                        // Its own for each: the button of one that is still seen would
                        // otherwise answer for the next.
                        .setData(Uri.fromParts("room", question.session + "/" + question.who, null))
                        .putExtra(SESSION, question.session)
                        .putExtra(WHO, question.who)
                        .putExtra(YES, yes),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        return new Notification.Action.Builder(Icon.createWithResource(app, icon), says, pressed).build();
    }

    private static Notification.Builder builder(String channel) {
        Notification.Builder builder = new Notification.Builder(app, channel)
                .setSmallIcon(android.R.drawable.ic_menu_share)
                .setCategory(Notification.CATEGORY_SERVICE)
                .setShowWhen(false)
                .setOnlyAlertOnce(true);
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
