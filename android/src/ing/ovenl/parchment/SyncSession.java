package ing.ovenl.parchment;

import android.Manifest;
import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.service.notification.StatusBarNotification;
import android.widget.Toast;

import java.util.LinkedHashSet;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;

/** An explicit, time-limited LAN session. Never start it at boot or from a job. */
public final class SyncSession extends Service {
    private static final int ID = 0x5053;
    private static final String CHANNEL = "extended_sync";
    private static final String STOP = "ing.ovenl.parchment.STOP_SYNC";
    private static final long DURATION = TimeUnit.HOURS.toMillis(1);

    static boolean active(Context context) {
        for (StatusBarNotification alert : context.getSystemService(NotificationManager.class)
                .getActiveNotifications()) {
            if (alert.getId() == ID && CHANNEL.equals(alert.getNotification().getChannelId())) {
                return true;
            }
        }
        return false;
    }

    static String start(Activity activity) {
        if (Build.VERSION.SDK_INT >= 33 && activity.checkSelfPermission(
                Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            activity.runOnUiThread(() -> activity.requestPermissions(
                    new String[]{Manifest.permission.POST_NOTIFICATIONS}, ID));
            return "permission";
        }
        NotificationManager manager = activity.getSystemService(NotificationManager.class);
        manager.createNotificationChannel(new NotificationChannel(
                CHANNEL, "Extended LAN sync", NotificationManager.IMPORTANCE_LOW));
        if (!manager.areNotificationsEnabled()
                || manager.getNotificationChannel(CHANNEL).getImportance()
                == NotificationManager.IMPORTANCE_NONE) return "blocked";
        activity.startForegroundService(new Intent(activity, SyncSession.class));
        return "";
    }

    static void permissionsChanged(Activity activity, int code, int[] grants) {
        if (code != ID) return;
        if (grants.length == 1 && grants[0] == PackageManager.PERMISSION_GRANTED) {
            try {
                if (start(activity).isEmpty()) return;
            } catch (RuntimeException ignored) {
                Toast.makeText(activity, "Could not start LAN sync. Try again.", Toast.LENGTH_LONG).show();
                return;
            }
        }
        Toast.makeText(activity, "Allow notifications to keep the LAN sync controls available.",
                Toast.LENGTH_LONG).show();
    }

    static void stop(Context context) {
        context.stopService(new Intent(context, SyncSession.class));
    }

    private final Handler main = new Handler(Looper.getMainLooper());
    private final ScheduledExecutorService worker = Executors.newSingleThreadScheduledExecutor();
    private final LinkedHashSet<Network> available = new LinkedHashSet<>();
    private final ConnectivityManager.NetworkCallback callback =
            new ConnectivityManager.NetworkCallback() {
                @Override public void onAvailable(Network network) {
                    if (registered && available.add(network) && available.size() == 1) selectNetwork();
                }

                @Override public void onLost(Network network) {
                    if (registered && available.remove(network) && network.equals(selected)) {
                        selectNetwork();
                    }
                }
            };
    private boolean registered;
    private long deadline;
    private PowerManager.WakeLock wakeLock;
    private Network selected;
    private SyncJob.Exchange exchange;
    private ScheduledFuture<?> repeat;

    private Notification notification() {
        PendingIntent stop = PendingIntent.getService(this, ID,
                new Intent(this, SyncSession.class).setAction(STOP), PendingIntent.FLAG_IMMUTABLE);
        Intent open = new Intent(this, ParchmentActivity.class)
                .setAction(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        Notification.Builder builder = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(android.R.drawable.stat_notify_sync)
                .setCategory(Notification.CATEGORY_SERVICE)
                .setContentTitle("Parchment LAN sync")
                .setContentText(selected == null ? "Waiting for Wi-Fi or Ethernet"
                        : "Syncing with paired devices")
                .setWhen(System.currentTimeMillis() + Math.max(0, deadline - SystemClock.elapsedRealtime()))
                .setUsesChronometer(true).setChronometerCountDown(true)
                .setContentIntent(PendingIntent.getActivity(this, ID, open, PendingIntent.FLAG_IMMUTABLE))
                .setDeleteIntent(stop)
                .addAction(new Notification.Action.Builder(null, "Stop", stop).build())
                .setOnlyAlertOnce(true).setOngoing(true);
        if (Build.VERSION.SDK_INT >= 31) {
            builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        }
        return builder.build();
    }

    @Override public int onStartCommand(Intent intent, int flags, int id) {
        if (intent == null || STOP.equals(intent.getAction())) {
            stopSelf();
            return START_NOT_STICKY;
        }
        if (registered) return START_NOT_STICKY;
        deadline = SystemClock.elapsedRealtime() + DURATION;
        startForeground(ID, notification());
        wakeLock = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK,
                "Parchment:ExtendedSync");
        getSystemService(ConnectivityManager.class).registerNetworkCallback(SyncJob.lan(), callback, main);
        registered = true;
        main.postDelayed(this::stopSelf, DURATION);
        return START_NOT_STICKY;
    }

    private void stopExchange() {
        if (repeat != null) repeat.cancel(false);
        if (exchange != null) exchange.stop();
        if (wakeLock != null && wakeLock.isHeld()) wakeLock.release();
    }

    // All selection and lifecycle transitions run on the main looper. Worker
    // closures capture only their own cancellation token and selected network.
    private void selectNetwork() {
        stopExchange();
        long remaining = deadline - SystemClock.elapsedRealtime();
        if (remaining <= 0) {
            stopSelf();
            return;
        }
        selected = available.isEmpty() ? null : available.iterator().next();
        getSystemService(NotificationManager.class).notify(ID, notification());
        if (selected == null) return;
        wakeLock.acquire(remaining);
        SyncJob.Exchange pass = new SyncJob.Exchange();
        exchange = pass;
        Network network = selected;
        repeat = worker.scheduleWithFixedDelay(() -> {
            if (SystemClock.elapsedRealtime() >= deadline) {
                main.post(this::stopSelf);
            } else {
                pass.run(this, network, true);
            }
        }, 0, 3, TimeUnit.SECONDS);
    }

    @Override public void onTimeout(int startId, int type) {
        stopSelf();
    }

    @Override public void onDestroy() {
        main.removeCallbacksAndMessages(null);
        if (registered) {
            registered = false;
            getSystemService(ConnectivityManager.class).unregisterNetworkCallback(callback);
        }
        stopExchange();
        worker.shutdownNow();
        stopForeground(STOP_FOREGROUND_REMOVE);
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent) { return null; }
}
