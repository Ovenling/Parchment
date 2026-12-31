package ing.ovenl.parchment;

import android.Manifest;
import android.app.Activity;
import android.app.AlarmManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Build;
import android.provider.Settings;
import android.util.Log;

import org.json.JSONObject;

import java.time.LocalDateTime;
import java.time.ZoneId;
import java.time.format.DateTimeFormatter;
import java.util.Map;

/** One wakeup for all workspaces. No notification, intent or receipt contains note text. */
public final class Reminders extends BroadcastReceiver {
    private static final String CHANNEL = "task_reminders";
    private static final String SILENT = "quiet_task_reminders";
    private static final int REQUEST = 4731;
    private static final int NOTIFICATION = 1;
    private static final String SESSION = "locked";

    // Accessed under the class monitor. An encrypted workspace never enters
    // SharedPreferences. Its alarm becomes a no-op if Android kills the process.
    private static JSONObject session;

    private static native String plan(String schedules, String receipts, String wallTime,
                                      String plainPath, String fileIdentity);

    private static SharedPreferences registrations(Context context) {
        return context.getSharedPreferences("reminders", Context.MODE_PRIVATE);
    }

    private static NotificationManager notifications(Context context) {
        return context.getSystemService(NotificationManager.class);
    }

    private static String channelId(Context context) {
        SharedPreferences audio = context.getSharedPreferences("reminder_audio", Context.MODE_PRIVATE);
        return audio.getBoolean("audible", true) ? CHANNEL : SILENT;
    }

    private static boolean allowed(Context context) {
        NotificationManager manager = notifications(context);
        NotificationChannel channel = manager.getNotificationChannel(channelId(context));
        return manager.areNotificationsEnabled()
                && (channel == null || channel.getImportance() != NotificationManager.IMPORTANCE_NONE);
    }

    private static void request(Activity activity) {
        if (Build.VERSION.SDK_INT >= 33 && activity.checkSelfPermission(
                Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            activity.runOnUiThread(() -> activity.requestPermissions(
                    new String[]{Manifest.permission.POST_NOTIFICATIONS}, REQUEST));
        }
    }

    static synchronized String call(ParchmentActivity activity, String payload) throws Exception {
        JSONObject request = new JSONObject(payload);
        String key = request.getString("workspace");
        String file = request.getString("file");
        boolean encrypted = request.getBoolean("encrypted");
        boolean enabled = request.getBoolean("enabled");
        boolean audible = request.getBoolean("audible");
        SharedPreferences audio = activity.getSharedPreferences("reminder_audio", Context.MODE_PRIVATE);
        if (audio.getBoolean("audible", true) != audible) {
            audio.edit().putBoolean("audible", audible).apply();
        }
        SharedPreferences prefs = registrations(activity);
        NotificationManager manager = notifications(activity);
        switch (request.getString("action")) {
            case "open":
                // Switching workspaces, replacing a file and turning on
                // encryption must all retire the previous queue.
                if (session != null && (!encrypted || !key.equals(session.optString("workspace"))
                        || !file.equals(session.optString("file")) || !enabled)) {
                    session = null;
                    manager.cancel(SESSION, NOTIFICATION);
                }
                String existing = prefs.getString(key, null);
                if (existing != null && (encrypted || !file.equals(new JSONObject(existing).optString("file")))) {
                    prefs.edit().remove(key).apply();
                    manager.cancel(key, NOTIFICATION);
                }
                if (!encrypted) enabled = prefs.contains(key);
                if (!enabled) schedule(activity, false);
                break;
            case "replace":
                if (enabled) {
                    if (request.optBoolean("ask")) request(activity);
                    JSONObject record = encrypted ? session : new JSONObject(prefs.getString(key, "{}"));
                    if (record == null) record = new JSONObject();
                    record.put("file", file).put("schedules", request.getString("schedules"));
                    if (encrypted) session = record.put("workspace", key);
                    else prefs.edit().putString(key, record.put("path", request.getString("path"))
                            .toString()).apply();
                } else {
                    if (encrypted) session = null;
                    else prefs.edit().remove(key).apply();
                    manager.cancel(encrypted ? SESSION : key, NOTIFICATION);
                }
                schedule(activity, false);
                break;
            case "tick":
                schedule(activity, false);
                break;
            case "settings":
                Intent settings = new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                        .putExtra(Settings.EXTRA_APP_PACKAGE, activity.getPackageName());
                activity.runOnUiThread(() -> activity.startActivity(settings));
                break;
            case "status":
                break;
            default:
                throw new IllegalArgumentException("Unknown reminder operation");
        }
        return new JSONObject().put("enabled", enabled).put("allowed", allowed(activity)).toString();
    }

    static synchronized void clearSession(Context context) {
        if (session == null) return;
        session = null;
        notifications(context).cancel(SESSION, NOTIFICATION);
        refresh(context, false);
    }

    static void permissionsChanged(Context context, int code) {
        if (code == REQUEST) refresh(context, false);
    }

    static void syncFinished(Context context) {
        // The JobService runs in a separate process. Read preferences and
        // access the volatile encrypted session only in the main process.
        context.sendBroadcast(new Intent(context, Reminders.class));
    }

    @Override public void onReceive(Context context, Intent intent) {
        PendingResult result = goAsync();
        new Thread(() -> {
            try {
                refresh(context, true);
            } finally {
                result.finish();
            }
        }, "parchment-reminders").start();
    }

    private static synchronized void refresh(Context context, boolean reload) {
        try {
            schedule(context, reload);
        } catch (Exception | LinkageError error) {
            Log.w("Parchment", "Could not refresh reminders");
        }
    }

    private static void schedule(Context context, boolean reload) throws Exception {
        SharedPreferences prefs = registrations(context);
        Map<String, ?> records = prefs.getAll();
        if (session != null || !records.isEmpty()) {
            // A boot or alarm broadcast can be the first entry point into
            // this process. NativeActivity may never have run.
            System.loadLibrary("parchment");
            NotificationManager manager = notifications(context);
            manager.createNotificationChannel(new NotificationChannel(
                    CHANNEL, "Task reminders", NotificationManager.IMPORTANCE_DEFAULT));
            NotificationChannel silent = new NotificationChannel(
                    SILENT, "Quiet task reminders", NotificationManager.IMPORTANCE_LOW);
            silent.setSound(null, null);
            manager.createNotificationChannel(silent);
        }
        ZoneId zone = ZoneId.systemDefault();
        String now = LocalDateTime.now(zone).format(DateTimeFormatter.ISO_LOCAL_DATE_TIME);
        boolean allowed = allowed(context);
        long next = Long.MAX_VALUE;
        for (Map.Entry<String, ?> entry : records.entrySet()) {
            String key = entry.getKey();
            try {
                JSONObject record = new JSONObject((String) entry.getValue());
                next = Math.min(next, check(context, key, record, now, zone, allowed, reload));
                if (record.optBoolean("retired")) {
                    prefs.edit().remove(key).apply();
                    notifications(context).cancel(key, NOTIFICATION);
                } else if (!record.toString().equals(entry.getValue())) {
                    prefs.edit().putString(key, record.toString()).apply();
                }
            } catch (Exception error) {
                // A busy database must not send stale alerts or starve the
                // remaining workspaces. Retry with a fresh read.
                next = Math.min(next, System.currentTimeMillis() + 60_000);
            }
        }
        if (session != null) {
            next = Math.min(next, check(context, SESSION, session, now, zone, allowed, false));
        }
        AlarmManager alarms = context.getSystemService(AlarmManager.class);
        PendingIntent wake = PendingIntent.getBroadcast(context, REQUEST,
                new Intent(context, Reminders.class), PendingIntent.FLAG_IMMUTABLE);
        if (!allowed || next == Long.MAX_VALUE) {
            alarms.cancel(wake);
        } else {
            alarms.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, next, wake);
        }
    }

    private static long check(Context context, String tag, JSONObject record, String now,
                              ZoneId zone, boolean allowed, boolean reload) throws Exception {
        JSONObject plan = new JSONObject(plan(record.getString("schedules"),
                record.optString("sent", "[]"), now, reload ? record.getString("path") : "",
                record.getString("file")));
        if (plan.optBoolean("retired")) {
            record.put("retired", true);
            return Long.MAX_VALUE;
        }
        if (plan.has("schedules")) record.put("schedules", plan.getString("schedules"));
        int fresh = plan.getInt("fresh");
        int due = plan.getJSONArray("due").length();
        // Opening an encrypted workspace or opting in starts with the existing
        // backlog acknowledged for system delivery only. Cards remain pending.
        if (due == 0) {
            notifications(context).cancel(tag, NOTIFICATION);
        } else if (fresh > 0 && record.has("sent") && allowed) {
            post(context, tag, due);
        }
        if (allowed || !record.has("sent") || fresh == 0) {
            record.put("sent", plan.getJSONArray("due").toString());
        }
        if (plan.isNull("next")) return Long.MAX_VALUE;
        return LocalDateTime.parse(plan.getString("next")).atZone(zone).toInstant().toEpochMilli();
    }

    private static void post(Context context, String tag, int count) {
        Intent open = new Intent(context, ParchmentActivity.class)
                .setAction(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP
                        | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        PendingIntent tap = PendingIntent.getActivity(context, REQUEST, open, PendingIntent.FLAG_IMMUTABLE);
        Notification notification = new Notification.Builder(context, channelId(context))
                .setSmallIcon(android.R.drawable.ic_popup_reminder)
                .setCategory(Notification.CATEGORY_REMINDER)
                .setVisibility(Notification.VISIBILITY_SECRET)
                .setContentTitle(count + (count == 1 ? " reminder due" : " reminders due"))
                .setContentText("Open Parchment to see details.")
                .setContentIntent(tap)
                .setAutoCancel(true)
                .build();
        notifications(context).notify(tag, NOTIFICATION, notification);
    }
}
