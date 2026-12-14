package com.vyasvihaan.soundy;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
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

import java.net.URL;

/**
 * A thin, offline-friendly shell around the Soundy mixer. It remembers the
 * laptop address, keeps the screen awake during a show and reopens the mixer
 * automatically on launch. Everything else lives in the web app, so desk and
 * phone always run identical code.
 */
public class MainActivity extends Activity {
    private static final String PREFS = "soundy";
    private static final String KEY_URL = "url";
    private static final int BG = Color.parseColor("#0b0d10");
    private static final int PANEL = Color.parseColor("#11151b");
    private static final int LINE = Color.parseColor("#232a33");
    private static final int TEXT = Color.parseColor("#eef2f7");
    private static final int DIM = Color.parseColor("#8a95a3");
    private static final int AMBER = Color.parseColor("#ffb454");
    private static final int RED = Color.parseColor("#ff6b7a");
    private static final int INK = Color.parseColor("#231506");
    private static final int DEFAULT_PORT = 4400;

    private SharedPreferences prefs;
    private WebView web;
    private ProgressBar loading;
    private EditText input;
    private TextView error;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        prefs = getSharedPreferences(PREFS, MODE_PRIVATE);
        getWindow().setStatusBarColor(BG);
        getWindow().setNavigationBarColor(BG);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);

        String saved = prefs.getString(KEY_URL, "");
        showSetup(null);
        if (!saved.isEmpty()) {
            input.setText(saved);
            connect(saved);
        }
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
        LinearLayout.LayoutParams titleLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        titleLp.topMargin = dp(18);
        root.addView(title, titleLp);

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
        input.setHintTextColor(Color.parseColor("#5c6672"));
        input.setTextColor(TEXT);
        input.setTextSize(16);
        input.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        input.setImeOptions(EditorInfo.IME_ACTION_GO);
        input.setBackground(box(PANEL, LINE, 10));
        input.setPadding(dp(14), dp(12), dp(14), dp(12));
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

        Button go = new Button(this);
        go.setText("Connect");
        go.setAllCaps(false);
        go.setTextSize(16);
        go.setTextColor(INK);
        go.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        go.setBackground(box(AMBER, 0, 12));
        go.setStateListAnimator(null);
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

        input.setOnEditorActionListener(new android.widget.TextView.OnEditorActionListener() {
            @Override
            public boolean onEditorAction(android.widget.TextView v, int actionId, android.view.KeyEvent event) {
                if (actionId == EditorInfo.IME_ACTION_GO
                        || (event != null && event.getKeyCode() == android.view.KeyEvent.KEYCODE_ENTER)) {
                    connect(input.getText().toString());
                    return true;
                }
                return false;
            }
        });

        TextView help = label(
                "On the laptop: Pair phone.\nThe address is printed under the QR code. Both devices must be on the same Wi-Fi.",
                12, DIM, Typeface.NORMAL);
        LinearLayout.LayoutParams helpLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        helpLp.topMargin = dp(18);
        root.addView(help, helpLp);

        TextView version = label("Soundy Mixer · Android", 10, Color.parseColor("#5c6672"), Typeface.NORMAL);
        LinearLayout.LayoutParams versionLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        versionLp.topMargin = dp(30);
        root.addView(version, versionLp);

        setContentView(scroll);
    }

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

        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String loaded) {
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
                        showSetup("Could not reach " + target
                                + "\n\nIs Soundy running on the laptop? Are both devices on the same Wi-Fi?");
                    }
                });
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
    }

    private void releaseWebView() {
        if (web == null) return;
        WebView old = web;
        web = null;
        loading = null;
        ViewGroup parent = (ViewGroup) old.getParent();
        if (parent != null) parent.removeView(old);
        old.stopLoading();
        old.loadUrl("about:blank");
        old.destroy();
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
            String last = prefs.getString(KEY_URL, "");
            showSetup(null);
            if (input != null) input.setText(last);
            return;
        }
        super.onBackPressed();
    }
}
