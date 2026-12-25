package dev.talix.grimoire.mobile;

import android.annotation.SuppressLint;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.net.ConnectivityManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.ViewGroup;
import android.webkit.CookieManager;
import android.webkit.GeolocationPermissions;
import android.webkit.PermissionRequest;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import android.widget.TextView;
import android.widget.Toast;

import androidx.activity.ComponentActivity;
import androidx.activity.OnBackPressedCallback;
import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.webkit.WebViewAssetLoader;
import androidx.webkit.WebViewCompat;
import androidx.webkit.WebViewFeature;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayInputStream;
import java.util.Collections;
import java.util.HashMap;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;

/** Shows the bundled phone page and answers its bridge calls. */
public final class MainActivity extends ComponentActivity {
    static final String HOST = "appassets.androidplatform.net";
    static final String ORIGIN = "https://" + HOST;
    static final String START = ORIGIN + "/www/phone.html";
    // The Mac's page policy, plus blob: media for recordings and no frames or plugins.
    private static final String CSP = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; "
            + "font-src 'self' data:; media-src 'self' data: blob:; connect-src 'self'; frame-src 'none'; object-src 'none'; "
            + "frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
    private static final int MESSAGE_LIMIT = 6 << 20;

    private final ExecutorService work = Executors.newFixedThreadPool(6);
    // A long poll for each Mac must leave the request pool free for messages and approvals.
    private final ExecutorService polls = Executors.newCachedThreadPool();
    private MacClient client;
    private Permissions permissions;
    private Listening listening;
    private Speaking speaking;
    private Scanning scanning;
    private ActivityResultLauncher<Intent> fileLauncher;
    private ValueCallback<Uri[]> files;

    private WebView web;
    private WebViewAssetLoader assets;
    // Bumped on each page load, so replies meant for an earlier page are dropped.
    private int page;
    // True once the current page has sent a bridge message, so it can take grimoireOpen.
    private boolean ready;
    private record Destination(String tab, String deviceId) {}
    private Destination pendingOpen;
    private String pendingPairing;
    private boolean opening;
    private boolean destroyed;
    private boolean canGoBack;
    private OnBackPressedCallback backCallback;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        permissions = new Permissions(this);
        fileLauncher = registerForActivityResult(new ActivityResultContracts.StartActivityForResult(), result -> {
            ValueCallback<Uri[]> callback = files;
            files = null;
            if (callback == null) return;
            Intent data = result.getData();
            Uri[] picked = null;
            if (result.getResultCode() == RESULT_OK && data != null) {
                ClipData clip = data.getClipData();
                if (clip != null && clip.getItemCount() > 0) {
                    picked = new Uri[clip.getItemCount()];
                    for (int i = 0; i < picked.length; i++) picked[i] = clip.getItemAt(i).getUri();
                } else {
                    picked = WebChromeClient.FileChooserParams.parseResult(result.getResultCode(), data);
                }
            }
            callback.onReceiveValue(picked);
        });
        client = new MacClient(
                getApplicationContext(),
                new PairingStore(getApplicationContext()),
                getSystemService(ConnectivityManager.class));
        listening = new Listening(this, permissions);
        speaking = new Speaking(this);
        scanning = new Scanning(this);
        takeTab(getIntent());
        takePairing(getIntent());

        if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
            showError(getString(R.string.error_webview_old));
            return;
        }
        try {
            web = new WebView(this);
        } catch (RuntimeException e) {
            // Thrown while Android System WebView is missing or mid-update.
            showError(getString(R.string.error_webview_missing));
            return;
        }
        setUp(web);

        boolean night = (getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
        int background = getColor(night ? R.color.night : R.color.paper);
        web.setBackgroundColor(background);
        FrameLayout root = new FrameLayout(this);
        root.setBackgroundColor(background);
        root.addView(web, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        WindowCompat.setDecorFitsSystemWindows(getWindow(), false);
        ViewCompat.setOnApplyWindowInsetsListener(root, (view, insets) -> {
            Insets edge = insets.getInsets(WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout() | WindowInsetsCompat.Type.ime());
            view.setPadding(edge.left, edge.top, edge.right, edge.bottom);
            return WindowInsetsCompat.CONSUMED;
        });
        setContentView(root);
        WindowCompat.getInsetsController(getWindow(), root).setAppearanceLightStatusBars(!night);
        WindowCompat.getInsetsController(getWindow(), root).setAppearanceLightNavigationBars(!night);

        // Only intercept Back when the page reports a dismissible conversation, review, or sheet;
        // leaving this disabled on root screens allows Android's native predictive back-to-home preview.
        backCallback = new OnBackPressedCallback(false) {
            @Override
            public void handleOnBackPressed() {
                WebView current = web;
                if (current == null || !ready) {
                    setEnabled(false);
                    getOnBackPressedDispatcher().onBackPressed();
                    setEnabled(canGoBack);
                    return;
                }
                current.evaluateJavascript("typeof window.grimoireBack==='function'&&window.grimoireBack()", value -> {
                    if (!"true".equals(value) && !destroyed) {
                        setEnabled(false);
                        getOnBackPressedDispatcher().onBackPressed();
                        setEnabled(canGoBack);
                    }
                });
            }
        };
        getOnBackPressedDispatcher().addCallback(this, backCallback);

        web.loadUrl(START);
    }

    @SuppressLint("SetJavaScriptEnabled")
    private void setUp(WebView view) {
        WebSettings settings = view.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setAllowFileAccess(false);
        settings.setAllowContentAccess(false);
        settings.setGeolocationEnabled(false);
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
        settings.setSupportMultipleWindows(false);
        settings.setJavaScriptCanOpenWindowsAutomatically(false);
        settings.setTextZoom(Math.round(getResources().getConfiguration().fontScale * 100f));
        CookieManager.getInstance().setAcceptCookie(false);
        CookieManager.getInstance().setAcceptThirdPartyCookies(view, false);
        WebView.setWebContentsDebuggingEnabled((getApplicationInfo().flags & ApplicationInfo.FLAG_DEBUGGABLE) != 0);

        WebViewAssetLoader.AssetsPathHandler bundled = new WebViewAssetLoader.AssetsPathHandler(this);
        assets = new WebViewAssetLoader.Builder()
                .setDomain(HOST)
                .addPathHandler("/www/", path -> path.contains("..") ? null : bundled.handle("www/" + path))
                .build();

        // Only the bundled page's main frame gets window.Grimoire.
        WebViewCompat.addWebMessageListener(view, "Grimoire", Collections.singleton(ORIGIN),
                (source, message, origin, mainFrame, replies) -> {
                    if (mainFrame && ORIGIN.equals(origin.toString())) receive(message.getData());
                });

        view.setWebViewClient(new WebViewClient() {
            @Override
            public WebResourceResponse shouldInterceptRequest(WebView v, WebResourceRequest request) {
                return serve(request.getUrl());
            }

            @Override
            public boolean shouldOverrideUrlLoading(WebView v, WebResourceRequest request) {
                Uri url = request.getUrl();
                if (bundled(url)) return false;
                String scheme = url.getScheme() == null ? "" : url.getScheme().toLowerCase(Locale.ROOT);
                if (request.isForMainFrame() && (scheme.equals("http") || scheme.equals("https") || scheme.equals("mailto")
                        || "slack://open".equals(url.toString())
                        || (request.hasGesture() && url.toString().matches("tel:[+][1-9][0-9]{6,14}")))) {
                    openOutside(url, scheme);
                }
                return true;
            }

            @Override
            public void onPageStarted(WebView v, String url, Bitmap favicon) {
                page++;
                v.setKeepScreenOn(false);
                listening.cancel(getString(R.string.listen_cancelled));
                speaking.silence();
                ready = false;
                opening = false;
                canGoBack = false;
                if (backCallback != null) backCallback.setEnabled(false);
            }

            @Override
            public void onReceivedHttpError(WebView v, WebResourceRequest request, WebResourceResponse response) {
                if (request.isForMainFrame()) failPage();
            }

            @Override
            public void onReceivedError(WebView v, WebResourceRequest request, WebResourceError error) {
                if (request.isForMainFrame()) failPage();
            }

            @Override
            public boolean onRenderProcessGone(WebView v, RenderProcessGoneDetail detail) {
                if (v == web) {
                    web = null;
                    v.destroy();
                    recreate();
                }
                return true;
            }
        });

        view.setWebChromeClient(new WebChromeClient() {
            @Override
            public boolean onShowFileChooser(WebView v, ValueCallback<Uri[]> callback, FileChooserParams params) {
                if (files != null) files.onReceiveValue(null);
                files = callback;
                Intent intent = params.createIntent();
                if (params.getMode() == FileChooserParams.MODE_OPEN_MULTIPLE) intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
                try {
                    fileLauncher.launch(intent);
                } catch (ActivityNotFoundException e) {
                    files = null;
                    callback.onReceiveValue(null);
                    Toast.makeText(MainActivity.this, R.string.error_no_file_picker, Toast.LENGTH_LONG).show();
                }
                return true;
            }

            @Override
            public void onPermissionRequest(PermissionRequest request) {
                // The page records through the bridge, never through getUserMedia.
                request.deny();
            }

            @Override
            public void onGeolocationPermissionsShowPrompt(String origin, GeolocationPermissions.Callback callback) {
                callback.invoke(origin, false, false);
            }
        });
    }

    /** The bundled page didn't load. Swap the WebView out after its callback returns. */
    private void failPage() {
        getWindow().getDecorView().post(() -> {
            if (!destroyed) showError(getString(R.string.error_missing_page));
        });
    }

    static boolean bundled(Uri url) {
        String path = url.getPath();
        return "https".equals(url.getScheme()) && HOST.equals(url.getHost()) && url.getPort() == -1
                && url.getUserInfo() == null && path != null && path.startsWith("/www/");
    }

    private WebResourceResponse serve(Uri url) {
        WebResourceResponse response = bundled(url) ? assets.shouldInterceptRequest(url) : null;
        if (response == null) {
            int status = bundled(url) ? 404 : 403;
            return new WebResourceResponse("text/plain", "utf-8", status, status == 404 ? "Not Found" : "Forbidden",
                    Collections.emptyMap(), new ByteArrayInputStream(new byte[0]));
        }
        Map<String, String> headers = new HashMap<>();
        headers.put("X-Content-Type-Options", "nosniff");
        headers.put("Referrer-Policy", "no-referrer");
        headers.put("Cache-Control", "no-cache");
        if ("text/html".equals(response.getMimeType())) headers.put("Content-Security-Policy", CSP);
        response.setResponseHeaders(headers);
        return response;
    }

    private void openOutside(Uri url, String scheme) {
        Intent intent = scheme.equals("tel") ? new Intent(Intent.ACTION_DIAL, url)
                : scheme.equals("mailto")
                ? new Intent(Intent.ACTION_SENDTO, url)
                : new Intent(Intent.ACTION_VIEW, url).addCategory(Intent.CATEGORY_BROWSABLE);
        try {
            startActivity(intent);
        } catch (ActivityNotFoundException e) {
            Toast.makeText(this, R.string.error_no_app_for_link, Toast.LENGTH_LONG).show();
        }
    }

    // ----- The bridge -----

    private void receive(String data) {
        if (data == null || data.length() > MESSAGE_LIMIT) return;
        JSONObject message;
        long id;
        try {
            message = new JSONObject(data);
            Object rawId = message.opt("id");
            if (!Rules.messageId(rawId)) return;
            id = ((Number) rawId).longValue();
        } catch (JSONException e) {
            return;
        }
        ready = true;
        deliverTab();
        deliverPairing();
        Reply reply = replyTo(id);
        String action = text(message, "action");
        if (action == null) {
            reply.fail("The message has no action.");
            return;
        }
        switch (action) {
            case "state":
                work.execute(() -> {
                    try {
                        reply.ok(client.state());
                    } catch (RuntimeException e) {
                        reply.fail("Couldn't read the saved Macs on this phone.");
                    }
                });
                break;
            case "connection":
                connection(message, reply);
                break;
            case "request":
                request(message, reply);
                break;
            case "forget": {
                Object profileId = message.opt("profileId");
                if (profileId == JSONObject.NULL) profileId = null;
                if (profileId != null && !(profileId instanceof String)) {
                    reply.fail("profileId must be a string.");
                    break;
                }
                String target = (String) profileId;
                work.execute(() -> {
                    try {
                        client.forget(target);
                        reply.ok("null");
                    } catch (MacClient.Refused e) {
                        reply.fail(e.getMessage());
                    } catch (RuntimeException e) {
                        reply.fail("Couldn't forget that Mac on this phone.");
                    }
                });
                break;
            }
            case "scan":
                scanning.scan(reply);
                break;
            case "awake":
                if (!(message.opt("on") instanceof Boolean)) {
                    reply.fail("awake needs a boolean.");
                    break;
                }
                web.setKeepScreenOn(message.optBoolean("on") && getLifecycle().getCurrentState().isAtLeast(androidx.lifecycle.Lifecycle.State.STARTED));
                reply.ok("null");
                break;
            case "listen":
                if (isFinishing() || !getLifecycle().getCurrentState().isAtLeast(androidx.lifecycle.Lifecycle.State.RESUMED)) {
                    reply.fail(getString(R.string.listen_background));
                    break;
                }
                speaking.silence();
                listening.cancel(getString(R.string.listen_cancelled));
                listening = new Listening(this, permissions);
                listening.listen(message.optBoolean("continuous"), reply);
                break;
            case "finish":
                listening.finish();
                reply.ok("null");
                break;
            case "cancel":
                listening.cancel(getString(R.string.listen_cancelled));
                reply.ok("null");
                break;
            case "speak": {
                String said = text(message, "text");
                if (said == null) {
                    reply.fail("speak needs text.");
                    break;
                }
                if (!getLifecycle().getCurrentState().isAtLeast(androidx.lifecycle.Lifecycle.State.RESUMED)) {
                    reply.fail("Return to Grimoire to hear the reply.");
                    break;
                }
                if (speaking.failed()) {
                    speaking.shutdown();
                    speaking = new Speaking(this);
                }
                speaking.speak(said, reply);
                break;
            }
            case "silence":
                speaking.silence();
                reply.ok("null");
                break;
            case "push":
                PushService.register(this, permissions, reply);
                break;
            case "haptic": {
                String style = text(message, "style");
                runOnUiThread(() -> {
                    if (web != null) performHaptic(web, style);
                });
                reply.ok("null");
                break;
            }
            case "nav": {
                boolean next = message.optBoolean("canGoBack", false);
                runOnUiThread(() -> {
                    canGoBack = next;
                    if (backCallback != null) backCallback.setEnabled(next);
                });
                reply.ok("null");
                break;
            }
            default:
                reply.fail("Unknown action: " + action);
        }
    }

    private void connection(JSONObject message, Reply reply) {
        Object mode = message.opt("mode");
        Object profileId = message.opt("profileId");
        if (mode == JSONObject.NULL) mode = null;
        if (profileId == JSONObject.NULL) profileId = null;
        if (mode != null && !(mode instanceof String)) {
            reply.fail("mode must be a string.");
            return;
        }
        if (profileId != null && !(profileId instanceof String)) {
            reply.fail("profileId must be a string.");
            return;
        }
        String requestedMode = (String) mode;
        String target = (String) profileId;
        work.execute(() -> {
            try {
                reply.ok(client.connection(target, requestedMode));
            } catch (MacClient.Refused e) {
                reply.fail(e.getMessage());
            } catch (RuntimeException e) {
                reply.fail("Couldn't read the connection status on this phone.");
            }
        });
    }

    private static void performHaptic(WebView view, String style) {
        int constant = HapticFeedbackConstants.KEYBOARD_TAP;
        if ("success".equals(style)) {
            constant = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
                    ? HapticFeedbackConstants.CONFIRM : HapticFeedbackConstants.CONTEXT_CLICK;
        } else if ("warning".equals(style) || "error".equals(style)) {
            constant = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
                    ? HapticFeedbackConstants.REJECT : HapticFeedbackConstants.LONG_PRESS;
        } else if ("medium".equals(style)) {
            constant = HapticFeedbackConstants.CONTEXT_CLICK;
        }
        view.performHapticFeedback(constant);
    }

    private void request(JSONObject message, Reply reply) {
        String method = text(message, "method");
        String path = text(message, "path");
        Object body = message.opt("body");
        Object origin = message.opt("origin");
        Object lan = message.opt("lan");
        Object mode = message.opt("mode");
        Object profileId = message.opt("profileId");
        if (profileId == JSONObject.NULL) profileId = null;
        if (body == JSONObject.NULL) body = null;
        if (origin == JSONObject.NULL) origin = null;
        if (lan == JSONObject.NULL) lan = null;
        if (mode == JSONObject.NULL) mode = null;
        if (method == null || path == null) {
            reply.fail("request needs a method and a path.");
            return;
        }
        if (body != null && !(body instanceof JSONObject)) {
            reply.fail("A request body must be an object.");
            return;
        }
        if (origin != null && !(origin instanceof String)) {
            reply.fail("origin must be a string.");
            return;
        }
        if (lan != null && !(lan instanceof JSONObject)) {
            reply.fail("lan must be an object.");
            return;
        }
        if (mode != null && !(mode instanceof String)) {
            reply.fail("mode must be a string.");
            return;
        }
        if (profileId != null && !(profileId instanceof String)) {
            reply.fail("profileId must be a string.");
            return;
        }
        String target = (String) profileId;
        JSONObject json = (JSONObject) body;
        String from = (String) origin;
        JSONObject lanJson = (JSONObject) lan;
        String requestedMode = (String) mode;
        ExecutorService executor = "/api/events".equals(Rules.route(path)) ? polls : work;
        executor.execute(() -> {
            try {
                reply.ok(client.request(target, method, path, json, from, lanJson, requestedMode));
            } catch (MacClient.Refused e) {
                reply.fail(e.getMessage());
            } catch (RuntimeException e) {
                reply.fail("The request failed on this phone.");
            }
        });
    }

    private static String text(JSONObject message, String key) {
        Object value = message.opt(key);
        return value instanceof String ? (String) value : null;
    }

    /** Sends window.grimoireReply(id, resultJSON, error) once, to the page that asked. */
    private Reply replyTo(long id) {
        int asked = page;
        AtomicBoolean sent = new AtomicBoolean();
        return new Reply() {
            @Override
            public void started() {
                runOnUiThread(() -> {
                    if (destroyed || web == null || page != asked) return;
                    web.evaluateJavascript("window.grimoireStarted&&window.grimoireStarted(" + id + ")", null);
                });
            }

            @Override
            public void ok(String json) {
                send("JSON.parse(" + Rules.jsString(json) + ")", "null");
            }

            @Override
            public void fail(String error) {
                send("null", Rules.jsString(error));
            }

            private void send(String result, String error) {
                if (!sent.compareAndSet(false, true)) return;
                runOnUiThread(() -> {
                    if (destroyed || web == null || page != asked) return;
                    web.evaluateJavascript("window.grimoireReply&&window.grimoireReply(" + id + "," + result + "," + error + ")", null);
                });
            }
        };
    }

    // ----- Opening a tab from a notification -----

    private void takeTab(Intent intent) {
        String tab = intent == null ? null : Rules.tab(intent.getStringExtra(PushService.EXTRA_TAB));
        if (intent != null) intent.removeExtra(PushService.EXTRA_TAB);
        if (tab == null) return;
        pendingOpen = new Destination(tab, intent.getStringExtra(PushService.EXTRA_DEVICE));
        intent.removeExtra(PushService.EXTRA_DEVICE);
        deliverTab();
    }

    private void deliverTab() {
        if (pendingOpen == null || !ready || opening || web == null) return;
        Destination target = pendingOpen;
        String args = Rules.jsString(target.tab()) + "," + Rules.jsString(target.deviceId());
        int asked = page;
        opening = true;
        web.evaluateJavascript("typeof window.grimoireOpen==='function'?(window.grimoireOpen(" + args + "),true):false", value -> {
            if (page != asked) return;
            opening = false;
            if ("true".equals(value) && target == pendingOpen) pendingOpen = null;
            if (pendingOpen != null && pendingOpen != target) deliverTab();
        });
    }

    // ----- Pairing from a grimoire://pair link -----

    private void takePairing(Intent intent) {
        Uri data = intent == null ? null : intent.getData();
        if (data == null || !"grimoire".equals(data.getScheme()) || !"pair".equals(data.getHost())) return;
        intent.setData(null);
        pendingPairing = data.toString();
        deliverPairing();
    }

    private void deliverPairing() {
        if (pendingPairing == null || !ready || web == null) return;
        String link = pendingPairing;
        int asked = page;
        web.evaluateJavascript("typeof window.grimoirePairing==='function'?(window.grimoirePairing(" + Rules.jsString(link) + "),true):false", value -> {
            if (page == asked && "true".equals(value) && link.equals(pendingPairing)) pendingPairing = null;
        });
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        takeTab(intent);
        takePairing(intent);
    }

    // ----- Lifecycle -----

    @Override
    protected void onStart() {
        super.onStart();
        PushService.inForeground = true;
        if (client != null) client.onForeground();
        if (web != null) web.onResume();
    }

    @Override
    protected void onStop() {
        PushService.inForeground = false;
        if (client != null) client.onBackground();
        // A microphone permission prompt pauses the activity while the page is still visible.
        if (web != null) {
            web.setKeepScreenOn(false);
            web.onPause();
        }
        listening.cancel(getString(R.string.listen_background));
        speaking.silence();
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        destroyed = true;
        listening.cancel(getString(R.string.listen_background));
        speaking.shutdown();
        if (client != null) client.close();
        polls.shutdownNow();
        work.shutdownNow();
        if (files != null) files.onReceiveValue(null);
        files = null;
        if (web != null) web.destroy();
        web = null;
        super.onDestroy();
    }

    private void showError(String message) {
        if (web != null) {
            web.destroy();
            web = null;
        }
        TextView text = new TextView(this);
        text.setText(message);
        text.setTextSize(17);
        text.setGravity(Gravity.CENTER);
        int pad = Math.round(24 * getResources().getDisplayMetrics().density);
        text.setPadding(pad, pad, pad, pad);
        setContentView(text);
    }
}
