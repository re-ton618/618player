package com.player618.media;

import android.app.Activity;
import android.app.Application;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.drawable.Icon;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaMetadata;
import android.media.MediaMetadataRetriever;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Log;

import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * The system's side of playback: the media session (lock screen, headset
 * buttons, the shade's player with its progress bar), its notification, and
 * the foreground service that keeps the process playing in the background;
 * and what happens to the sound from outside: the headphones that go, and
 * the call or the other app that takes it (audio focus).
 *
 * <p>Rust tells it what plays ({@link #update}, {@link #clear}) from the
 * engine's thread; what the user asks of it goes back through
 * {@link #command}, which Rust registers. Everything here runs on the main
 * thread.
 */
public final class Playback {
    private static final String TAG = "618player";

    // What {@link #command} asks; Rust's `platform::media::Remote`.
    static final int PLAY = 1;
    static final int PAUSE = 2;
    static final int TOGGLE = 3;
    static final int NEXT = 4;
    static final int PREVIOUS = 5;
    static final int SEEK = 6;
    /** The app goes away: playback stops and the notification with it. */
    static final int STOP = 7;
    /** The headphones went, or another app took the sound for good. */
    static final int LOST = 8;
    /** A call or another app takes the sound for a while: {@link #RESTORED} follows. */
    static final int INTERRUPTED = 9;
    /** Something short is said over the music, which is lowered until {@link #RESTORED}. */
    static final int LOWERED = 10;
    /** The sound is the app's again, after either. */
    static final int RESTORED = 11;

    static final String ACTION_TOGGLE = "com.player618.media.TOGGLE";
    static final String ACTION_NEXT = "com.player618.media.NEXT";
    static final String ACTION_PREVIOUS = "com.player618.media.PREVIOUS";
    static final String ACTION_DISMISS = "com.player618.media.DISMISS";

    private static final String CHANNEL = "playback";
    static final int NOTIFICATION = 618;
    private static final String ACTIVITY = "com.longbridge.nsh.AppActivity";
    private static final int ART_SIZE = 512;

    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final ExecutorService ART = Executors.newSingleThreadExecutor(r -> {
        Thread thread = new Thread(r, "618player-artwork");
        thread.setDaemon(true);
        return thread;
    });

    private static Application app;
    private static MediaSession session;
    /** What plays, as Rust last told it; null: nothing. */
    private static Now now;
    /** The service while it runs, foreground or not. */
    private static Service service;
    private static boolean foreground;
    /** The artwork of {@link #artPath}'s file, once read; null: none (yet). */
    private static String artPath;
    private static Bitmap art;
    /** The app's activity went away: what its engine still says is not shown. */
    private static boolean closed;

    /** Audio focus is not asked for, or was given back. */
    private static final int NONE = 0;
    private static final int HELD = 1;
    /** Another app has it for a while: the system says when it is back. */
    private static final int AWAY = 2;
    /** Another app took it for good. Not asked for again until what plays was paused and is played. */
    private static final int GONE = 3;
    private static int focus = NONE;
    private static AudioFocusRequest focusRequest;
    /** Something began to play that has yet to ask for the focus. */
    private static boolean focusDue;
    /** Rust was told the sound is interrupted or lowered, and not yet that it is restored. */
    private static boolean hushed;
    /** Hears that the sound is about to come out of the speaker; null while nobody listens for it. */
    private static BroadcastReceiver noisy;

    private Playback() {}

    /** What Rust last said plays. */
    private static final class Now {
        final String title;
        final String artist;
        final String album;
        final String path;
        final long durationMs;
        final long positionMs;
        final boolean playing;
        /** It is paused only until an interruption is over. */
        final boolean waiting;
        /** When {@link #positionMs} was where playback was. */
        final long at;

        Now(String title, String artist, String album, String path, long durationMs, long positionMs,
                boolean playing, boolean waiting) {
            this.title = title;
            this.artist = artist;
            this.album = album;
            this.path = path;
            this.durationMs = durationMs;
            this.positionMs = positionMs;
            this.playing = playing;
            this.waiting = waiting;
            this.at = SystemClock.elapsedRealtime();
        }

        /** It sounds, or will by itself: the process is kept for it. */
        boolean kept() {
            return playing || waiting;
        }
    }

    /**
     * Rust's: the track that is loaded, where it is, whether it sounds, and
     * whether it is paused only until an interruption is over. Any thread.
     */
    public static void update(Context context, String title, String artist, String album, String path,
            long durationMs, long positionMs, boolean playing, boolean waiting) {
        Application application = (Application) context.getApplicationContext();
        Now next = new Now(title, artist, album, path, durationMs, positionMs, playing, waiting);
        MAIN.post(() -> {
            if (closed) return;
            init(application);
            show(next);
        });
    }

    /** Rust's: nothing is loaded. Any thread. */
    public static void clear(Context context) {
        MAIN.post(Playback::end);
    }

    /** Into Rust: what the user asked of playback. Registered by Rust as it first calls in. */
    private static native void command(int code, long value);

    private static boolean send(int code, long value) {
        try {
            command(code, value);
            return true;
        } catch (UnsatisfiedLinkError e) {
            // A process the system started for the service alone: no app to ask.
            return false;
        }
    }

    private static void init(Application application) {
        if (app != null) return;
        app = application;
        NotificationChannel channel = new NotificationChannel(CHANNEL, "Playback",
                NotificationManager.IMPORTANCE_LOW);
        channel.setDescription("What is playing, with its controls");
        channel.setShowBadge(false);
        manager().createNotificationChannel(channel);

        session = new MediaSession(app, "618player");
        session.setCallback(new MediaSession.Callback() {
            @Override public void onPlay() { send(PLAY, 0); }
            @Override public void onPause() { send(PAUSE, 0); }
            @Override public void onSkipToNext() { send(NEXT, 0); }
            @Override public void onSkipToPrevious() { send(PREVIOUS, 0); }
            @Override public void onStop() { send(PAUSE, 0); }
            @Override public void onSeekTo(long position) { send(SEEK, Math.max(0, position)); }
        }, MAIN);
        PendingIntent open = openApp();
        if (open != null) session.setSessionActivity(open);

        app.registerActivityLifecycleCallbacks(new Application.ActivityLifecycleCallbacks() {
            @Override public void onActivityCreated(Activity a, Bundle state) {
                if (ACTIVITY.equals(a.getClass().getName())) closed = false;
            }
            @Override public void onActivityDestroyed(Activity a) {
                // The app's activity going for good takes its engine with it:
                // nothing would be left to answer the controls.
                if (ACTIVITY.equals(a.getClass().getName()) && !a.isChangingConfigurations()) close();
            }
            @Override public void onActivityStarted(Activity a) {}
            @Override public void onActivityResumed(Activity a) {}
            @Override public void onActivityPaused(Activity a) {}
            @Override public void onActivityStopped(Activity a) {}
            @Override public void onActivitySaveInstanceState(Activity a, Bundle state) {}
        });
    }

    private static void show(Now next) {
        Now before = now;
        now = next;
        if (before == null || !same(before.path, next.path)) loadArt(next.path);
        session.setMetadata(metadata(next));
        session.setPlaybackState(state(next));
        if (!session.isActive()) session.setActive(true);
        listenForNoise(next.kept());
        if (next.playing) {
            // While the focus is away or gone, what still plays does not ask
            // for it back: Rust may not have paused it yet, or a room plays on
            // in silence. What the user started again since does.
            boolean started = before == null || !before.playing;
            if (focus == NONE || (focus == AWAY && started)) focusDue = true;
        } else {
            focusDue = false;
            if (!next.waiting) dropFocus();
        }
        present();
    }

    /**
     * The notification, and the service foreground while something sounds or
     * waits for an interruption to end: Android 12+ might not let it back
     * into the foreground then.
     */
    private static void present() {
        if (now == null) return;
        Notification notification = notification(now);
        if (now.kept()) {
            if (service == null) {
                try {
                    app.startForegroundService(new Intent(app, PlaybackService.class));
                } catch (RuntimeException e) {
                    Log.w(TAG, "playback service not started", e);
                    manager().notify(NOTIFICATION, notification);
                    takeFocus();
                }
                // The service shows it as it starts ({@link #attach}).
                return;
            }
            promote(service, notification);
            takeFocus();
        } else {
            if (service != null && foreground) {
                // Paused: the system may stop the app, and the user may swipe the notification away.
                service.stopForeground(Service.STOP_FOREGROUND_DETACH);
                foreground = false;
            }
            manager().notify(NOTIFICATION, notification);
        }
    }

    private static void promote(Service s, Notification notification) {
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                s.startForeground(NOTIFICATION, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
            } else {
                s.startForeground(NOTIFICATION, notification);
            }
            foreground = true;
        } catch (RuntimeException e) {
            // Android 12+ lets an app in the background go foreground only when the user asked.
            Log.w(TAG, "playback service not foreground", e);
            manager().notify(NOTIFICATION, notification);
        }
    }

    /**
     * The service started: for the foreground ({@link #present}), it is to be
     * foreground at once; then as playback says.
     */
    static void attach(Service s, boolean forForeground) {
        service = s;
        if (now == null || app == null) {
            // Started with nothing to show: the process came back for a button
            // of a notification the last one left, which answers nothing now.
            if (forForeground && app != null) {
                // Playback ended as the service started: Android still wants it foreground
                // once before it stops.
                promote(s, new Notification.Builder(app, CHANNEL)
                        .setSmallIcon(android.R.drawable.ic_media_play)
                        .build());
                s.stopForeground(Service.STOP_FOREGROUND_REMOVE);
                foreground = false;
            }
            manager().cancel(NOTIFICATION);
            s.stopSelf();
            service = null;
            return;
        }
        if (forForeground) promote(s, notification(now));
        if (now.kept()) takeFocus();
        else present();
    }

    /**
     * Asks for the audio focus, if what plays has yet to: other apps' music
     * stops for it. Android 15+ gives it only to an app in front or with a
     * foreground service, so this comes after {@link #promote}.
     */
    private static void takeFocus() {
        if (!focusDue) return;
        focusDue = false;
        if (focusRequest == null) {
            focusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_MEDIA)
                            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                            .build())
                    // Played during a call: heard once that ends.
                    .setAcceptsDelayedFocusGain(true)
                    .setOnAudioFocusChangeListener(Playback::focusChanged, MAIN)
                    .build();
        }
        switch (audio().requestAudioFocus(focusRequest)) {
            case AudioManager.AUDIOFOCUS_REQUEST_GRANTED:
                focus = HELD;
                restored();
                break;
            case AudioManager.AUDIOFOCUS_REQUEST_DELAYED:
                focus = AWAY;
                interrupted();
                break;
            default:
                // Refused though nobody else holds it for long: the user
                // asked for the music, which plays as it did before.
                Log.w(TAG, "audio focus refused");
                focus = NONE;
                restored();
        }
    }

    /** Paused by the user, or nothing plays any more: other apps may go on. */
    private static void dropFocus() {
        focusDue = false;
        if (focus == HELD || focus == AWAY) audio().abandonAudioFocusRequest(focusRequest);
        focus = NONE;
    }

    /** The system's word on the audio focus. */
    private static void focusChanged(int change) {
        // One that was on its way as the focus was given back.
        if (focus == NONE) return;
        switch (change) {
            case AudioManager.AUDIOFOCUS_GAIN:
                focus = HELD;
                restored();
                break;
            case AudioManager.AUDIOFOCUS_LOSS:
                focus = GONE;
                send(LOST, 0);
                break;
            case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK:
                // The system lowers some players itself, but not Rust's (AAudio).
                focus = AWAY;
                hushed = true;
                send(LOWERED, 0);
                break;
            case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT:
                focus = AWAY;
                interrupted();
                break;
            default:
        }
    }

    private static void interrupted() {
        hushed = true;
        send(INTERRUPTED, 0);
    }

    private static void restored() {
        if (!hushed) return;
        hushed = false;
        send(RESTORED, 0);
    }

    /**
     * Whether to hear that the headphones were unplugged or a Bluetooth
     * headset went: also while an interruption is waited out, after which
     * the music would come out of the speaker.
     */
    private static void listenForNoise(boolean listen) {
        if (listen == (noisy != null)) return;
        if (!listen) {
            app.unregisterReceiver(noisy);
            noisy = null;
            return;
        }
        noisy = new BroadcastReceiver() {
            @Override
            public void onReceive(Context context, Intent intent) {
                // One already on its way as playback stopped is not for it.
                if (noisy == this) send(LOST, 0);
            }
        };
        IntentFilter filter = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            app.registerReceiver(noisy, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            app.registerReceiver(noisy, filter);
        }
    }

    private static AudioManager audio() {
        return (AudioManager) app.getSystemService(Context.AUDIO_SERVICE);
    }

    static void detach(Service s) {
        if (service == s) {
            service = null;
            foreground = false;
        }
    }

    /** A button of the notification. */
    static void action(String action) {
        int code;
        switch (action) {
            case ACTION_TOGGLE: code = TOGGLE; break;
            case ACTION_NEXT: code = NEXT; break;
            case ACTION_PREVIOUS: code = PREVIOUS; break;
            case ACTION_DISMISS:
                // Swiped away while paused: it stays paused, and goes.
                send(PAUSE, 0);
                end();
                return;
            default: return;
        }
        if (!send(code, 0)) end();
    }

    /** The app was swiped away from the recent apps. */
    static void taskRemoved() {
        close();
    }

    /** The app's UI is gone for good: playback stops, and the session and notification go. */
    private static void close() {
        closed = true;
        send(STOP, 0);
        end();
        // The next activity's engine was told nothing of it.
        hushed = false;
    }

    /** Nothing plays: the notification and the service go, the session rests. */
    private static void end() {
        now = null;
        artPath = null;
        art = null;
        if (app != null) {
            listenForNoise(false);
            dropFocus();
        }
        if (session != null) {
            session.setPlaybackState(new PlaybackState.Builder()
                    .setState(PlaybackState.STATE_STOPPED, 0, 0f)
                    .build());
            session.setActive(false);
        }
        if (service != null) {
            service.stopForeground(Service.STOP_FOREGROUND_REMOVE);
            service.stopSelf();
            service = null;
            foreground = false;
        }
        if (app != null || service != null) manager().cancel(NOTIFICATION);
    }

    private static MediaMetadata metadata(Now n) {
        MediaMetadata.Builder builder = new MediaMetadata.Builder()
                .putString(MediaMetadata.METADATA_KEY_TITLE, n.title)
                .putString(MediaMetadata.METADATA_KEY_ARTIST, n.artist)
                .putString(MediaMetadata.METADATA_KEY_ALBUM, n.album);
        // The shade's progress bar is the duration's: without one, none.
        if (n.durationMs > 0) builder.putLong(MediaMetadata.METADATA_KEY_DURATION, n.durationMs);
        if (art != null && same(artPath, n.path)) builder.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, art);
        return builder.build();
    }

    private static PlaybackState state(Now n) {
        long actions = PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE
                | PlaybackState.ACTION_PLAY_PAUSE | PlaybackState.ACTION_SKIP_TO_NEXT
                | PlaybackState.ACTION_SKIP_TO_PREVIOUS | PlaybackState.ACTION_STOP;
        if (n.durationMs > 0) actions |= PlaybackState.ACTION_SEEK_TO;
        // The system moves the position on from `at` at the speed given.
        return new PlaybackState.Builder()
                .setActions(actions)
                .setState(n.playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED,
                        n.positionMs, n.playing ? 1f : 0f, n.at)
                .build();
    }

    private static Notification notification(Now n) {
        Notification.Builder builder = new Notification.Builder(app, CHANNEL)
                .setSmallIcon(android.R.drawable.ic_media_play)
                .setContentTitle(n.title)
                .setContentText(line(n.artist, n.album))
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setCategory(Notification.CATEGORY_TRANSPORT)
                .setShowWhen(false)
                .setOnlyAlertOnce(true)
                .setOngoing(n.kept())
                .setDeleteIntent(serviceIntent(ACTION_DISMISS, 4))
                .addAction(action(android.R.drawable.ic_media_previous, "Previous", ACTION_PREVIOUS, 1))
                .addAction(n.kept()
                        ? action(android.R.drawable.ic_media_pause, "Pause", ACTION_TOGGLE, 2)
                        : action(android.R.drawable.ic_media_play, "Play", ACTION_TOGGLE, 2))
                .addAction(action(android.R.drawable.ic_media_next, "Next", ACTION_NEXT, 3))
                .setStyle(new Notification.MediaStyle()
                        .setMediaSession(session.getSessionToken())
                        .setShowActionsInCompactView(0, 1, 2));
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        }
        PendingIntent open = openApp();
        if (open != null) builder.setContentIntent(open);
        if (art != null && same(artPath, n.path)) builder.setLargeIcon(art);
        return builder.build();
    }

    private static Notification.Action action(int icon, String label, String action, int code) {
        return new Notification.Action.Builder(Icon.createWithResource(app, icon), label,
                serviceIntent(action, code)).build();
    }

    private static PendingIntent serviceIntent(String action, int code) {
        Intent intent = new Intent(app, PlaybackService.class).setAction(action);
        return PendingIntent.getService(app, code, intent,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    private static PendingIntent openApp() {
        Intent launch = app.getPackageManager().getLaunchIntentForPackage(app.getPackageName());
        if (launch == null) return null;
        launch.setPackage(null);
        launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED);
        return PendingIntent.getActivity(app, 0, launch,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    /** Reads the artwork embedded in the file at `path` off the main thread, then shows it. */
    private static void loadArt(String path) {
        artPath = path;
        art = null;
        if (path == null) return;
        ART.execute(() -> {
            Bitmap read = readArt(path);
            MAIN.post(() -> {
                if (read == null || !same(artPath, path) || now == null) return;
                art = read;
                session.setMetadata(metadata(now));
                present();
            });
        });
    }

    private static Bitmap readArt(String path) {
        MediaMetadataRetriever retriever = new MediaMetadataRetriever();
        try {
            retriever.setDataSource(path);
            byte[] bytes = retriever.getEmbeddedPicture();
            if (bytes == null) return null;
            BitmapFactory.Options bounds = new BitmapFactory.Options();
            bounds.inJustDecodeBounds = true;
            BitmapFactory.decodeByteArray(bytes, 0, bytes.length, bounds);
            BitmapFactory.Options options = new BitmapFactory.Options();
            options.inSampleSize = 1;
            while (Math.max(bounds.outWidth, bounds.outHeight) / (options.inSampleSize * 2) >= ART_SIZE) {
                options.inSampleSize *= 2;
            }
            return BitmapFactory.decodeByteArray(bytes, 0, bytes.length, options);
        } catch (RuntimeException e) {
            return null;
        } finally {
            try {
                retriever.release();
            } catch (Exception ignored) {
                // Nothing to keep.
            }
        }
    }

    private static String line(String artist, String album) {
        if (artist != null && album != null) return artist + " \u2014 " + album;
        return artist != null ? artist : album;
    }

    private static boolean same(String a, String b) {
        return a == null ? b == null : a.equals(b);
    }

    /** The app's, or the service's in a process the system started for it alone. */
    private static NotificationManager manager() {
        Context context = app != null ? app : service;
        return (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
    }
}
