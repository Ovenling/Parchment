package ing.ovenl.parchment;

import android.app.Activity;
import android.app.job.JobInfo;
import android.app.job.JobParameters;
import android.app.job.JobScheduler;
import android.app.job.JobService;
import android.content.ComponentName;
import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkRequest;
import android.net.wifi.WifiManager;
import android.util.Log;

/** One persisted schedule covers every opted-in workspace. The scheduler
 *  receives no workspace paths, keys, or device credentials. */
public final class SyncJob extends JobService {
    private static final int JOB = 0x50617263;
    private static final Object PASS = new Object();
    private static WifiManager.MulticastLock multicast;

    private static synchronized void reception(Context context, boolean acquire) {
        if (acquire) {
            if (multicast == null) {
                WifiManager wifi = context.getApplicationContext().getSystemService(WifiManager.class);
                if (wifi == null) return;
                multicast = wifi.createMulticastLock("Parchment LAN discovery");
                multicast.setReferenceCounted(true);
            }
            multicast.acquire();
        } else if (multicast != null && multicast.isHeld()) {
            multicast.release();
        }
    }

    static NetworkRequest lan() {
        return new NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .addTransportType(NetworkCapabilities.TRANSPORT_ETHERNET)
                .build();
    }

    static String call(Activity context, String method, String payload) {
        if (method.equals("sync.multicast")) {
            reception(context, payload.equals("on"));
            return "";
        }
        JobScheduler scheduler = context.getSystemService(JobScheduler.class);
        switch (method) {
            case "sync.schedule":
                if (scheduler.getPendingJob(JOB) == null) {
                    JobInfo job = new JobInfo.Builder(JOB, new ComponentName(context, SyncJob.class))
                        .setRequiredNetwork(lan())
                        .setPeriodic(15 * 60_000L)
                        .setPersisted(true)
                        .build();
                    if (scheduler.schedule(job) != JobScheduler.RESULT_SUCCESS) {
                        throw new IllegalStateException("Android could not schedule LAN sync.");
                    }
                }
                return "";
            case "sync.cancel":
                scheduler.cancel(JOB);
                SyncSession.stop(context);
                return "";
            case "sync.status":
                return scheduler.getPendingJob(JOB) != null ? "scheduled" : "missing";
            case "sync.extended":
                return SyncSession.active(context) ? "active" : "idle";
            case "sync.extend":
                if ("on".equals(payload)) return SyncSession.start(context);
                SyncSession.stop(context);
                return "";
            default:
                throw new IllegalArgumentException("Unknown sync operation");
        }
    }

    private static native void prepare();
    private static native boolean runPeers(String filesDir, boolean extended);
    private static native void cancel();

    private Exchange active;

    @Override public synchronized boolean onStartJob(JobParameters params) {
        if (SyncSession.active(this)) return false;
        Exchange pass = new Exchange();
        active = pass;
        new Thread(() -> {
            try {
                pass.run(this, params.getNetwork(), false);
            } finally {
                getMainExecutor().execute(() -> {
                    synchronized (this) {
                        if (active != pass) return;
                        active = null;
                        jobFinished(params, false);
                    }
                });
            }
        }, "Parchment LAN sync").start();
        return true;
    }

    // Both services share :sync. Only one pass at a time can own the process
    // network binding and native cancellation token. Cancellation never waits
    // for the LAN or another worker's cleanup.
    static final class Exchange {
        private boolean stopped;
        private boolean prepared;

        synchronized void stop() {
            stopped = true;
            if (prepared) cancel();
        }

        void run(Context context, Network network, boolean extended) {
            if (network == null) return;
            synchronized (PASS) {
                ConnectivityManager manager = context.getSystemService(ConnectivityManager.class);
                try {
                    System.loadLibrary("parchment");
                    synchronized (this) {
                        if (stopped) return;
                        prepare();
                        prepared = true;
                    }
                    if (!manager.bindProcessToNetwork(network)) return;
                    reception(context, true);
                    if (runPeers(context.getFilesDir().getAbsolutePath(), extended)) {
                        Reminders.syncFinished(context);
                    }
                } catch (RuntimeException | LinkageError error) {
                    Log.w("Parchment", "Background LAN sync interrupted.");
                } finally {
                    synchronized (this) {
                        if (prepared) {
                            cancel();
                            prepared = false;
                        }
                    }
                    reception(context, false);
                    manager.bindProcessToNetwork(null);
                }
            }
        }
    }

    @Override public synchronized boolean onStopJob(JobParameters params) {
        if (active != null) active.stop();
        active = null;
        return false; // The periodic schedule will run again.
    }
}
