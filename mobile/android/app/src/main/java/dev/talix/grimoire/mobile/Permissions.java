package dev.talix.grimoire.mobile;

import android.content.pm.PackageManager;

import androidx.activity.ComponentActivity;
import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.core.content.ContextCompat;

import java.util.function.Consumer;

/** Runtime permission prompts, one at a time. Create it before the activity starts. */
final class Permissions {
    private final ComponentActivity activity;
    private final ActivityResultLauncher<String> launcher;
    private Consumer<Boolean> waiting;

    Permissions(ComponentActivity activity) {
        this.activity = activity;
        launcher = activity.registerForActivityResult(new ActivityResultContracts.RequestPermission(), granted -> {
            Consumer<Boolean> done = waiting;
            waiting = null;
            if (done != null) done.accept(granted);
        });
    }

    void request(String permission, Consumer<Boolean> done) {
        if (ContextCompat.checkSelfPermission(activity, permission) == PackageManager.PERMISSION_GRANTED) {
            done.accept(true);
            return;
        }
        if (waiting != null) {
            // Android shows one prompt at a time; refuse rather than drop the earlier one.
            done.accept(false);
            return;
        }
        waiting = done;
        launcher.launch(permission);
    }
}
