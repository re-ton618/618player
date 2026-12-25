package com.player618;

import android.app.Activity;
import android.app.Application;
import android.os.Bundle;

import java.util.ArrayList;
import java.util.List;

/**
 * The app's activity, for what goes on beside it: the services. Its engine
 * goes with it, and a new one comes with the next. Of two, as when the app is
 * opened again while the one before still closes, only the newest counts, and
 * the one before is over as that one begins. Everything here runs on the main
 * thread.
 */
public final class Screen {
    private static final String ACTIVITY = "com.longbridge.nsh.AppActivity";

    private static final List<Follower> followers = new ArrayList<>();
    /** The one that counts; null: none, or none was seen yet. */
    private static Activity current;
    /** Who follows it first does so for an app that is being used. */
    private static boolean inFront = true;

    private Screen() {}

    /** Hears of the activity that counts. */
    public abstract static class Follower {
        /** There is one, whose engine is still to come. */
        public void opened() {}

        /** The user looks at it. */
        public void resumed() {}

        /** The user looks at something else, or at nothing. */
        public void hidden() {}

        /** It is gone for good, and its engine: whatever that still says comes too late. */
        public abstract void closed();
    }

    /** Has {@code follower} hear of the activity from now on. */
    public static void follow(Application app, Follower follower) {
        if (followers.isEmpty()) app.registerActivityLifecycleCallbacks(new Callbacks());
        followers.add(follower);
    }

    /** Whether the user looks at the app. */
    public static boolean inFront() {
        return inFront;
    }

    private static void closed() {
        current = null;
        inFront = false;
        for (Follower follower : followers) follower.closed();
    }

    private static boolean isApps(Activity a) {
        return ACTIVITY.equals(a.getClass().getName());
    }

    private static final class Callbacks implements Application.ActivityLifecycleCallbacks {
        @Override public void onActivityCreated(Activity a, Bundle state) {
            if (!isApps(a)) return;
            if (current != null) closed();
            current = a;
            for (Follower follower : followers) follower.opened();
        }

        @Override public void onActivityResumed(Activity a) {
            if (!isApps(a)) return;
            if (current == null) current = a;
            if (current != a) return;
            inFront = true;
            for (Follower follower : followers) follower.resumed();
        }

        @Override public void onActivityPaused(Activity a) {
            if (!isApps(a)) return;
            if (current == null) current = a;
            if (current == a) inFront = false;
        }

        @Override public void onActivityDestroyed(Activity a) {
            if (!isApps(a) || current != null && current != a) return;
            // Made again at once, for another size of the screen, say: its engine stays.
            if (a.isChangingConfigurations()) current = null;
            else closed();
        }

        @Override public void onActivityStarted(Activity a) {}
        @Override public void onActivityStopped(Activity a) {
            if (!isApps(a) || current != a || a.isChangingConfigurations()) return;
            for (Follower follower : followers) follower.hidden();
        }
        @Override public void onActivitySaveInstanceState(Activity a, Bundle state) {}
    }
}
