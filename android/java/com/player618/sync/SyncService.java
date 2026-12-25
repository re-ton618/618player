package com.player618.sync;

import android.app.Service;
import android.content.Intent;
import android.os.IBinder;

/**
 * Keeps a sync with another device going while the app is in the background
 * and the screen is off ({@link Sync}), and is the target of its
 * notification's Stop.
 */
public final class SyncService extends Service {
    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && Sync.ACTION_STOP.equals(intent.getAction())) {
            Sync.stopPressed(this);
        } else {
            Sync.attach(this);
        }
        return START_NOT_STICKY;
    }

    /** Swiped away from the recent apps: the sync ends with the app. */
    @Override
    public void onTaskRemoved(Intent root) {
        Sync.taskRemoved();
        super.onTaskRemoved(root);
    }

    @Override
    public void onDestroy() {
        Sync.detach(this);
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
