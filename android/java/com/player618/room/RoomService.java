package com.player618.room;

import android.app.Service;
import android.content.Intent;
import android.os.IBinder;

/**
 * Keeps a room going while the app is in the background and nothing sounds
 * ({@link Room}), and is the target of its notifications' buttons.
 */
public final class RoomService extends Service {
    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && Room.ACTION_LEAVE.equals(intent.getAction())) {
            Room.leavePressed(this);
        } else if (intent != null && Room.ACTION_ANSWER.equals(intent.getAction())) {
            Room.answerPressed(this, intent);
        } else {
            Room.attach(this);
        }
        return START_NOT_STICKY;
    }

    /** Swiped away from the recent apps: the room is left with the app. */
    @Override
    public void onTaskRemoved(Intent root) {
        Room.taskRemoved();
        super.onTaskRemoved(root);
    }

    @Override
    public void onDestroy() {
        Room.detach(this);
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
