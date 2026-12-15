package com.vyasvihaan.soundy;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageInfo;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Bundle;
import android.text.InputType;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.TextView;

import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.net.SocketTimeoutException;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * A thin shell around the Soundy mixer. It finds the laptop on the local Wi-Fi
 * by itself (UDP probe), remembers the last address, keeps the screen awake
 * during a show and reopens the mixer on launch. Everything else lives in the
 * web app, so desk and phone always run identical code.
 */
public class MainActivity extends Activity {
    private static final String PREFS = "soundy";
    private static final String KEY_URL = "url";
    private static final int BG = Color.parseColor("#0b0d10");
    private static final int PANEL = Color.parseColor("#11151b");
    private static final int LINE = Color.parseColor("#232a33");
    private static final int TEXT = Color.parseColor("#eef2f7");
    private static final int DIM = Color.parseColor("#8a95a3");
    private static final int FAINT = Color.parseColor("#5c6672");
    private static final int AMBER = Color.parseColor("#ffb454");
    private static final int RED = Color.parseColor("#ff6b7a");
    private static final int INK = Color.parseColor("#231506");
    private static final int DEFAULT_PORT = 4400;
    private static final int DISCOVERY_BASE = 4401;
    private static final int DISCOVERY_SPAN = 10;
    private static final int DISCOVERY_TIMEOUT = 2600;
    private static final int PAGE_TIMEOUT = 15000;

    private static final Pattern REPLY_URL = Pattern.compile("\"url\"\\s*:\\s*\"([^\"]+)\"");
    private static final Pattern REPLY_APP = Pattern.compile("\"app\"\\s*:\\s*\"soundy\"");

    private SharedPreferences prefs;
    private WebView web;
    private ProgressBar loading;
    private TextView status;
    private TextView error;
    private EditText input;
    private volatile boolean discovering = false;
    private boolean pageLoaded = false;
    private Runnable pageTimeout = null;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        prefs = getSharedPreferences(PREFS, MODE_PRIVATE);
        getWindow().setStatusBarColor(BG);
        getWindow().setNavigationBarColor(BG);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        findAndConnect(prefs.getString(KEY_URL, ""), true);
    }

    @Override
    protected void onDestroy() {
        releaseWebView();
        super.onDestroy();
    }

    private int dp(float value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private GradientDrawable box(int fill, int stroke, float radiusDp) {
        GradientDrawable d = new GradientDrawable();
        d.setColor(fill);
        d.setCornerRadius(dp(radiusDp));
        if (stroke != 0) d.setStroke(dp(1), stroke);
        return d;
    }

    private TextView label(String text, int sizeSp, int color, int weight) {
        TextView view = new TextView(this);
        view.setText(text);
        view.setTextSize(sizeSp);
        view.setTextColor(color);
        view.setTypeface(Typeface.DEFAULT, weight);
        view.setLineSpacing(dp(2), 1f);
        return view;
    }

    private LinearLayout.LayoutParams marginTop(int value, int width, int height) {
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(width, height);
        lp.topMargin = dp(value);
        return lp;
    }

    private String versionName() {
        try {
            PackageInfo info = getPackageManager().getPackageInfo(getPackageName(), 0);
            return info.versionName == null ? "" : info.versionName;
        } catch (Exception err) {
            return "";
        }
    }

    private Button button(String text, boolean primary) {
        Button button = new Button(this);
        button.setText(text);
        button.setAllCaps(false);
        button.setTextSize(15);
        button.setTextColor(primary ? INK : TEXT);
        button.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        button.setBackground(primary ? box(AMBER, 0, 12) : box(PANEL, LINE, 12));
        button.setStateListAnimator(null);
        return button;
    }

    private View bottomNote() {
        TextView note = label("Soundy Mixer " + versionName(), 10, FAINT, Typeface.NORMAL);
        note.setGravity(Gravity.CENTER);
        return note;
    }

    private TextView code(String text) {
        TextView view = new TextView(this);
        view.setText(text);
        view.setTextSize(12);
        view.setTextColor(AMBER);
        view.setTypeface(Typeface.MONOSPACE);
        view.setTextIsSelectable(true);
        view.setLineSpacing(dp(2), 1f);
        return view;
    }

    // ---- Looking for the laptop -------------------------------------------

    private void showSplash(String message) {
        releaseWebView();

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setGravity(Gravity.CENTER);
        root.setBackgroundColor(BG);
        root.setPadding(dp(30), dp(30), dp(30), dp(30));

        ImageView mark = new ImageView(this);
        mark.setImageResource(R.mipmap.ic_launcher);
        root.addView(mark, new LinearLayout.LayoutParams(dp(72), dp(72)));

        TextView title = label("SOUNDY", 26, TEXT, Typeface.BOLD);
        title.setLetterSpacing(0.22f);
        title.setGravity(Gravity.CENTER);
        root.addView(title, marginTop(18, ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        TextView sub = label("PHONE MIXER", 10, DIM, Typeface.BOLD);
        sub.setLetterSpacing(0.18f);
        sub.setGravity(Gravity.CENTER);
        root.addView(sub);

        ProgressBar spinner = new ProgressBar(this);
        LinearLayout.LayoutParams spinLp = new LinearLayout.LayoutParams(dp(30), dp(30));
        spinLp.topMargin = dp(34);
        root.addView(spinner, spinLp);

        status = label(message, 13, DIM, Typeface.NORMAL);
        status.setGravity(Gravity.CENTER);
        root.addView(status, marginTop(14, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        TextView hint = label("Same Wi-Fi as the laptop. Nothing leaves your network.", 11, FAINT, Typeface.NORMAL);
        hint.setGravity(Gravity.CENTER);
        root.addView(hint, marginTop(8, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        setContentView(root);
    }

    private void findAndConnect(final String fallback, final boolean useFallback) {
        showSplash("Looking for Soundy on your Wi-Fi…");
        new Thread(new Runnable() {
            @Override
            public void run() {
                final String found = discover();
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        if (found != null) {
                            prefs.edit().putString(KEY_URL, found).apply();
                            openMixer(found);
                        } else if (useFallback && fallback != null && !fallback.isEmpty()) {
                            openMixer(fallback);
                        } else {
                            showSetup("No Soundy found on this Wi-Fi yet.\n\n"
                                    + "Start Soundy on the laptop, keep both devices on the same Wi-Fi, then tap Find laptop. "
                                    + "You can also type the address printed under the QR in Pair phone.");
                        }
                    }
                });
            }
        }, "soundy-discovery").start();
    }

    /**
     * Broadcasts a small probe and waits for whichever Soundy instance answers
     * with a URL on this subnet. Returns null when nothing answers in time.
     */
    private String discover() {
        if (discovering) return null;
        discovering = true;
        DatagramSocket socket = null;
        try {
            socket = new DatagramSocket();
            socket.setBroadcast(true);

            byte[] probe = "{\"soundy\":\"discover\"}".getBytes(StandardCharsets.UTF_8);
            List<InetAddress> targets = new ArrayList<>();
            targets.add(InetAddress.getByName("255.255.255.255"));
            for (NetworkInterface nic : Collections.list(NetworkInterface.getNetworkInterfaces())) {
                try {
                    if (!nic.isUp() || nic.isLoopback()) continue;
                    for (InterfaceAddress address : nic.getInterfaceAddresses()) {
                        InetAddress broadcast = address.getBroadcast();
                        if (broadcast != null) targets.add(broadcast);
                    }
                } catch (Exception ignored) {
                    /* some virtual interfaces throw; skip them */
                }
            }
            Set<String> seen = new LinkedHashSet<>();
            List<InetAddress> unique = new ArrayList<>();
            for (InetAddress target : targets) {
                if (seen.add(target.getHostAddress())) unique.add(target);
            }

            byte[] buffer = new byte[512];
            long deadline = System.currentTimeMillis() + DISCOVERY_TIMEOUT;
            long nextSend = 0;
            while (System.currentTimeMillis() < deadline) {
                long now = System.currentTimeMillis();
                if (now >= nextSend) {
                    for (InetAddress target : unique) {
                        for (int port = DISCOVERY_BASE; port < DISCOVERY_BASE + DISCOVERY_SPAN; port += 1) {
                            try {
                                socket.send(new DatagramPacket(probe, probe.length, target, port));
                            } catch (Exception ignored) {
                                /* keep probing the rest */
                            }
                        }
                    }
                    nextSend = now + 700;
                }
                DatagramPacket reply = new DatagramPacket(buffer, buffer.length);
                try {
                    socket.receive(reply);
                } catch (SocketTimeoutException timeout) {
                    continue;
                }
                String text = new String(reply.getData(), 0, reply.getLength(), StandardCharsets.UTF_8);
                if (!REPLY_APP.matcher(text).find()) continue;
                Matcher match = REPLY_URL.matcher(text);
                if (!match.find()) continue;
                String url = normalize(match.group(1));
                if (url != null) return url;
            }
        } catch (Exception ignored) {
            /* no Wi-Fi, no UDP, or broadcasts blocked: fall through */
        } finally {
            if (socket != null) {
                try {
                    socket.close();
                } catch (Exception ignored) {
                    /* ignore */
                }
            }
            discovering = false;
        }
        return null;
    }

    // ---- Connecting --------------------------------------------------------

    private String normalize(String raw) {
        String value = raw == null ? "" : raw.trim();
        if (value.isEmpty()) return null;
        if (!value.matches("(?i)^https?://.*")) value = "http://" + value;
        try {
            URL url = new URL(value);
            String host = url.getHost();
            if (host == null || host.isEmpty()) return null;
            int port = url.getPort();
            StringBuilder out = new StringBuilder();
            out.append(url.getProtocol()).append("://").append(host);
            out.append(':').append(port > 0 ? port : DEFAULT_PORT);
            String path = url.getPath();
            if (path == null || path.isEmpty() || path.equals("/")) out.append("/mixer");
            else out.append(path);
            if (url.getQuery() != null) out.append('?').append(url.getQuery());
            return out.toString();
        } catch (Exception err) {
            return null;
        }
    }

    private void connect(String raw) {
        hideKeyboard();
        String url = normalize(raw);
        if (url == null) {
            if (error != null) {
                error.setText("Enter the address shown in Soundy, for example 192.168.1.20:4400");
                error.setVisibility(View.VISIBLE);
            }
            return;
        }
        prefs.edit().putString(KEY_URL, url).apply();
        openMixer(url);
    }

    private void openMixer(String url) {
        releaseWebView();
        pageLoaded = false;

        FrameLayout frame = new FrameLayout(this);
        frame.setBackgroundColor(BG);

        web = new WebView(this);
        web.setBackgroundColor(BG);
        web.setOverScrollMode(View.OVER_SCROLL_NEVER);

        WebSettings settings = web.getSettings();
        settings.setJavaScriptEnabled(true);
        settings.setDomStorageEnabled(true);
        settings.setDatabaseEnabled(true);
        settings.setMediaPlaybackRequiresUserGesture(false);
        settings.setSupportZoom(false);
        settings.setBuiltInZoomControls(false);
        settings.setUseWideViewPort(true);
        settings.setLoadWithOverviewMode(false);
        settings.setMixedContentMode(WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE);
        settings.setCacheMode(WebSettings.LOAD_DEFAULT);
        settings.setJavaScriptCanOpenWindowsAutomatically(false);

        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String loaded) {
                if (web != view) return;
                pageLoaded = true;
                clearTimeout(view);
                if (loading != null) loading.setVisibility(View.GONE);
            }

            @Override
            public void onReceivedError(final WebView view, WebResourceRequest request, WebResourceError detail) {
                if (request == null || !request.isForMainFrame()) return;
                final String target = request.getUrl() != null ? request.getUrl().toString() : url;
                view.post(new Runnable() {
                    @Override
                    public void run() {
                        if (web != view) return;
                        showProblem(url, "Could not reach the laptop at\n" + target);
                    }
                });
            }

            @Override
            public void onReceivedHttpError(final WebView view, WebResourceRequest request, WebResourceResponse response) {
                if (request == null || !request.isForMainFrame()) return;
                final int status = response == null ? 0 : response.getStatusCode();
                if (status < 400) return;
                view.post(new Runnable() {
                    @Override
                    public void run() {
                        if (web != view) return;
                        showProblem(url, "The laptop answered with HTTP " + status + ".");
                    }
                });
            }

            @Override
            public boolean onRenderProcessGone(WebView view, RenderProcessGoneDetail detail) {
                if (web != view) return true;
                releaseWebView();
                showProblem(url, "The phone's web engine had to restart.");
                return true;
            }
        });

        frame.addView(web, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        loading = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        loading.setIndeterminate(true);
        FrameLayout.LayoutParams spinnerLp = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(3), Gravity.TOP);
        frame.addView(loading, spinnerLp);

        setContentView(frame);
        web.loadUrl(url);

        final WebView target = web;
        pageTimeout = new Runnable() {
            @Override
            public void run() {
                if (web == target && !pageLoaded) {
                    showProblem(url, "The laptop did not answer in time.");
                }
            }
        };
        target.postDelayed(pageTimeout, PAGE_TIMEOUT);
    }

    private void clearTimeout(WebView view) {
        if (view != null && pageTimeout != null) view.removeCallbacks(pageTimeout);
        pageTimeout = null;
    }

    private void releaseWebView() {
        if (web == null) return;
        WebView old = web;
        web = null;
        loading = null;
        if (pageTimeout != null) {
            old.removeCallbacks(pageTimeout);
            pageTimeout = null;
        }
        ViewGroup parent = (ViewGroup) old.getParent();
        if (parent != null) parent.removeView(old);
        try {
            old.stopLoading();
        } catch (Exception ignored) {
            /* ignore */
        }
        old.loadUrl("about:blank");
        old.destroy();
    }

    // ---- Screens -----------------------------------------------------------

    private void showSetup(String message) {
        releaseWebView();

        ScrollView scroll = new ScrollView(this);
        scroll.setFillViewport(true);
        scroll.setBackgroundColor(BG);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(26), dp(40), dp(26), dp(28));
        scroll.addView(root, new ScrollView.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        ImageView mark = new ImageView(this);
        mark.setImageResource(R.mipmap.ic_launcher);
        root.addView(mark, new LinearLayout.LayoutParams(dp(64), dp(64)));

        TextView title = label("SOUNDY", 26, TEXT, Typeface.BOLD);
        title.setLetterSpacing(0.22f);
        root.addView(title, marginTop(18, ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        TextView sub = label("PHONE MIXER", 10, DIM, Typeface.BOLD);
        sub.setLetterSpacing(0.18f);
        root.addView(sub);

        TextView intro = label(
                "Faders for every sound that is playing, straight from the laptop in the wings.",
                14, DIM, Typeface.NORMAL);
        LinearLayout.LayoutParams introLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        introLp.topMargin = dp(18);
        introLp.bottomMargin = dp(26);
        root.addView(intro, introLp);

        TextView fieldLabel = label("LAPTOP ADDRESS", 10, DIM, Typeface.BOLD);
        fieldLabel.setLetterSpacing(0.12f);
        root.addView(fieldLabel);

        input = new EditText(this);
        input.setSingleLine(true);
        input.setHint("192.168.1.20:4400");
        input.setHintTextColor(FAINT);
        input.setTextColor(TEXT);
        input.setTextSize(16);
        input.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        input.setImeOptions(EditorInfo.IME_ACTION_GO);
        input.setBackground(box(PANEL, LINE, 10));
        input.setPadding(dp(14), dp(12), dp(14), dp(12));

        String saved = prefs.getString(KEY_URL, "");
        if (!saved.isEmpty()) input.setText(saved);
        LinearLayout.LayoutParams inputLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        inputLp.topMargin = dp(8);
        root.addView(input, inputLp);

        error = label("", 12, RED, Typeface.NORMAL);
        error.setVisibility(message == null ? View.GONE : View.VISIBLE);
        error.setText(message == null ? "" : message);
        LinearLayout.LayoutParams errorLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        errorLp.topMargin = dp(10);
        root.addView(error, errorLp);

        Button go = button("Connect", true);
        go.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                connect(input.getText().toString());
            }
        });
        LinearLayout.LayoutParams goLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(52));
        goLp.topMargin = dp(18);
        root.addView(go, goLp);

        Button find = button("Find laptop on Wi-Fi", false);
        find.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                hideKeyboard();
                findAndConnect("", false);
            }
        });
        LinearLayout.LayoutParams findLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(48));
        findLp.topMargin = dp(10);
        root.addView(find, findLp);

        input.setOnEditorActionListener(new TextView.OnEditorActionListener() {
            @Override
            public boolean onEditorAction(TextView v, int actionId, KeyEvent event) {
                if (actionId == EditorInfo.IME_ACTION_GO
                        || (event != null && event.getKeyCode() == KeyEvent.KEYCODE_ENTER)) {
                    connect(input.getText().toString());
                    return true;
                }
                return false;
            }
        });

        TextView help = label(
                "The address is printed under the QR code in Pair phone. Both devices must be on the same Wi-Fi.\n\n"
                        + "If the address is right but the phone cannot connect, allow Soundy through the laptop's firewall "
                        + "(or temporarily use the browser mixer instead).",
                12, DIM, Typeface.NORMAL);
        LinearLayout.LayoutParams helpLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        helpLp.topMargin = dp(18);
        root.addView(help, helpLp);

        TextView version = label("Soundy Mixer · Android " + versionName(), 10, FAINT, Typeface.NORMAL);
        LinearLayout.LayoutParams versionLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        versionLp.topMargin = dp(30);
        root.addView(version, versionLp);

        setContentView(scroll);
    }

    private void showProblem(final String url, String message) {
        releaseWebView();

        ScrollView scroll = new ScrollView(this);
        scroll.setFillViewport(true);
        scroll.setBackgroundColor(BG);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(dp(26), dp(40), dp(26), dp(28));
        scroll.addView(root, new ScrollView.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        ImageView mark = new ImageView(this);
        mark.setImageResource(R.mipmap.ic_launcher);
        root.addView(mark, new LinearLayout.LayoutParams(dp(56), dp(56)));

        TextView title = label("CAN'T REACH SOUNDY", 18, TEXT, Typeface.BOLD);
        title.setLetterSpacing(0.06f);
        root.addView(title, marginTop(20, ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        TextView detail = label(message, 13, DIM, Typeface.NORMAL);
        root.addView(detail, marginTop(12, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        TextView address = code(url);
        root.addView(address, marginTop(14, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        Button again = button("Try again", true);
        again.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                openMixer(url);
            }
        });
        LinearLayout.LayoutParams againLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(52));
        againLp.topMargin = dp(26);
        root.addView(again, againLp);

        Button find = button("Find laptop on Wi-Fi", false);
        find.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                findAndConnect(url, false);
            }
        });
        LinearLayout.LayoutParams findLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(48));
        findLp.topMargin = dp(10);
        root.addView(find, findLp);

        Button manual = button("Enter address", false);
        manual.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                showSetup(null);
            }
        });
        LinearLayout.LayoutParams manualLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(48));
        manualLp.topMargin = dp(10);
        root.addView(manual, manualLp);

        Button browser = button("Open in browser instead", false);
        browser.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                try {
                    startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
                } catch (Exception ignored) {
                    /* no browser on this phone */
                }
            }
        });
        LinearLayout.LayoutParams browserLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(48));
        browserLp.topMargin = dp(10);
        root.addView(browser, browserLp);

        TextView help = label(
                "Start Soundy on the laptop and keep both devices on the same Wi-Fi. "
                        + "If the address is right, allow Soundy through the laptop's firewall, "
                        + "then tap Try again.",
                12, DIM, Typeface.NORMAL);
        root.addView(help, marginTop(22, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        root.addView(bottomNote(), marginTop(30, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        setContentView(scroll);
    }

    private void hideKeyboard() {
        View focus = getCurrentFocus();
        if (focus == null) return;
        InputMethodManager ime = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
        if (ime != null) ime.hideSoftInputFromWindow(focus.getWindowToken(), 0);
        focus.clearFocus();
    }

    @Override
    public void onBackPressed() {
        if (web != null) {
            if (web.canGoBack()) {
                web.goBack();
                return;
            }
            showSetup(null);
            return;
        }
        super.onBackPressed();
    }
}
