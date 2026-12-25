package com.player618.files;

import android.app.Activity;
import android.app.Fragment;
import android.app.FragmentManager;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.os.storage.StorageManager;
import android.os.storage.StorageVolume;
import android.provider.DocumentsContract;
import android.util.Log;

import java.io.File;

/**
 * The system's folder dialog, for a folder of music: it answers with a
 * document, not with a path, and Rust works out from what it is called which
 * folder of the storage that is ({@code platform::picked_folder}). Nothing is
 * read through it, and nothing copied.
 */
public final class Folders {
    private static final String TAG = "618player";
    private static final String FRAGMENT = "com.player618.files.Folders";
    private static final int REQUEST = 0x618;

    private Folders() {}

    /**
     * Into Rust: whose document was picked, and what it is called there; both
     * null when the user picked none, and only the first when the dialog could
     * not be shown.
     */
    private static native void picked(String authority, String document);

    /** Rust's: shows the dialog over {@code activity}. The main thread. */
    public static void pick(Activity activity) {
        FragmentManager manager = activity.getFragmentManager();
        if (activity.isFinishing() || manager.isStateSaved()) {
            picked("", null);
            return;
        }
        Dialog dialog = (Dialog) manager.findFragmentByTag(FRAGMENT);
        if (dialog == null) {
            dialog = new Dialog();
            manager.beginTransaction().add(dialog, FRAGMENT).commitNow();
        }
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        if (Build.VERSION.SDK_INT <= Build.VERSION_CODES.Q) {
            // There it opens on what was used last, and has the phone's own
            // storage behind its menu; later ones open on that storage.
            intent.putExtra("android.content.extra.SHOW_ADVANCED", true);
            intent.putExtra(DocumentsContract.EXTRA_INITIAL_URI, DocumentsContract.buildDocumentUri(
                    "com.android.externalstorage.documents", "primary:"));
        }
        try {
            dialog.startActivityForResult(intent, REQUEST);
        } catch (ActivityNotFoundException | SecurityException e) {
            Log.w(TAG, "no folder dialog", e);
            picked("", null);
        }
    }

    /** Rust's: the storages there are, each its name in documents, a line feed, and its folder. */
    public static String[] volumes(Context context) {
        StorageManager manager = (StorageManager) context.getSystemService(Context.STORAGE_SERVICE);
        java.util.List<String> volumes = new java.util.ArrayList<>();
        for (StorageVolume volume : manager.getStorageVolumes()) {
            String name = volume.isPrimary() ? "primary" : volume.getUuid();
            File folder = null;
            if (volume.isPrimary()) {
                folder = Environment.getExternalStorageDirectory();
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                folder = volume.getDirectory();
            } else if (name != null) {
                folder = new File("/storage", name);
            }
            if (name != null && folder != null) volumes.add(name + "\n" + folder.getPath());
        }
        return volumes.toArray(new String[0]);
    }

    /** Hears the dialog's answer, which Android gives only to an activity or a part of one. */
    @SuppressWarnings("deprecation")
    public static final class Dialog extends Fragment {
        @Override
        public void onCreate(Bundle state) {
            super.onCreate(state);
            setRetainInstance(true);
        }

        @Override
        public void onActivityResult(int request, int result, Intent data) {
            if (request != REQUEST) return;
            Uri tree = result == Activity.RESULT_OK && data != null ? data.getData() : null;
            try {
                if (tree == null) picked(null, null);
                else picked(tree.getAuthority(), DocumentsContract.getTreeDocumentId(tree));
            } catch (IllegalArgumentException e) {
                Log.w(TAG, "no folder was picked: " + tree, e);
                picked("", null);
            } catch (UnsatisfiedLinkError e) {
                // The process was killed under the dialog, and this one did not ask.
                Log.w(TAG, "nobody waits for the folder", e);
            }
        }
    }
}
