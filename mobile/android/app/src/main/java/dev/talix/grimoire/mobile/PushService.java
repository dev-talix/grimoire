package dev.talix.grimoire.mobile;

import android.Manifest;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Build;

import androidx.core.app.NotificationCompat;
import androidx.core.app.NotificationManagerCompat;
import androidx.core.content.ContextCompat;

import com.google.firebase.FirebaseApp;
import com.google.firebase.messaging.FirebaseMessaging;
import com.google.firebase.messaging.FirebaseMessagingService;
import com.google.firebase.messaging.RemoteMessage;

import org.json.JSONException;
import org.json.JSONObject;

import java.util.Map;

/**
 * Firebase Cloud Messaging, only in builds that include google-services.json. Shows a notification
 * for each message; tapping it opens the tab named in the message's "tab" data field.
 */
public final class PushService extends FirebaseMessagingService {
    static volatile boolean inForeground;
    static final String CHANNEL = "alerts";
    static final String EXTRA_TAB = "tab";
    static final String EXTRA_DEVICE = "deviceId";

    /** Asks for notification permission, then returns {platform, token} for this install. */
    // getToken is deprecated in favor of FID registration; the Mac side expects a registration token.
    @SuppressWarnings("deprecation")
    static void register(Context activity, Permissions permissions, Reply reply) {
        if (FirebaseApp.getApps(activity).isEmpty()) {
            reply.fail("Push notifications aren't set up in this build of Grimoire.");
            return;
        }
        String off = "Notifications are off for Grimoire. Turn them on in Settings, Apps, Grimoire, Notifications.";
        Runnable fetch = () -> {
            if (!NotificationManagerCompat.from(activity).areNotificationsEnabled()) {
                reply.fail(off);
                return;
            }
            channel(activity);
            FirebaseMessaging messaging = FirebaseMessaging.getInstance();
            messaging.getToken().addOnCompleteListener(task -> {
                String token = task.isSuccessful() ? task.getResult() : null;
                if (token == null || token.isEmpty()) {
                    Exception e = task.getException();
                    reply.fail("Couldn't register for push notifications" + (e != null && e.getMessage() != null ? ": " + e.getMessage() : "."));
                    return;
                }
                try {
                    reply.ok(new JSONObject().put("platform", "android").put("token", token).toString());
                } catch (JSONException e) {
                    reply.fail("Couldn't register for push notifications.");
                }
            });
        };
        if (Build.VERSION.SDK_INT >= 33) {
            permissions.request(Manifest.permission.POST_NOTIFICATIONS, granted -> {
                if (granted) fetch.run();
                else reply.fail(off);
            });
        } else {
            fetch.run();
        }
    }

    @Override
    public void onMessageReceived(RemoteMessage message) {
        if (inForeground) return;
        Map<String, String> data = message.getData();
        RemoteMessage.Notification shown = message.getNotification();
        String title = shown != null && shown.getTitle() != null ? shown.getTitle() : data.get("title");
        String body = shown != null && shown.getBody() != null ? shown.getBody() : data.get("body");
        String tab = Rules.tab(data.get("tab"));

        Intent open = new Intent(this, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        if (tab != null) open.putExtra(EXTRA_TAB, tab);
        String deviceId = data.get(EXTRA_DEVICE);
        if (deviceId != null) open.putExtra(EXTRA_DEVICE, deviceId);
        int request = java.util.Objects.hash(tab, deviceId);
        PendingIntent tap = PendingIntent.getActivity(this, request, open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);

        channel(this);
        NotificationCompat.Builder notification = new NotificationCompat.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(title != null ? title : getString(R.string.app_name))
                .setContentText(body != null ? body : getString(R.string.push_default_body))
                .setAutoCancel(true)
                .setPriority(NotificationCompat.PRIORITY_HIGH)
                .setContentIntent(tap);
        if (Build.VERSION.SDK_INT >= 33
                && ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            return;
        }
        NotificationManagerCompat.from(this).notify(tab == null ? 1 : request, notification.build());
    }

    private static void channel(Context context) {
        NotificationChannel channel = new NotificationChannel(CHANNEL, context.getString(R.string.push_channel), NotificationManager.IMPORTANCE_HIGH);
        context.getSystemService(NotificationManager.class).createNotificationChannel(channel);
    }
}
