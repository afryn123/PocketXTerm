package com.pocketxterm.app;

import android.content.Context;
import android.app.KeyguardManager;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.view.inputmethod.InputMethodManager;
import android.webkit.WebView;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.test.core.app.ActivityScenario;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;
import org.json.JSONObject;
import org.json.JSONTokener;
import org.junit.Test;
import org.junit.runner.RunWith;
import static org.junit.Assert.*;

/** Tests the real docked IME and scroll containment without a real SSH server. */
@RunWith(AndroidJUnit4.class)
public class TerminalLayoutInstrumentedTest {
    private static WebView findWebView(View view) {
        if (view instanceof WebView) return (WebView) view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                WebView found = findWebView(group.getChildAt(i));
                if (found != null) return found;
            }
        }
        return null;
    }

    private static String js(WebView webView, String script) throws Exception {
        CountDownLatch ready = new CountDownLatch(1);
        AtomicReference<String> value = new AtomicReference<>();
        InstrumentationRegistry.getInstrumentation().runOnMainSync(() -> webView.evaluateJavascript(script, result -> {
            value.set(result); ready.countDown();
        }));
        assertTrue("WebView did not answer", ready.await(5, TimeUnit.SECONDS));
        return value.get();
    }

    private static void waitFor(WebView webView, String predicate) throws Exception {
        long deadline = SystemClock.uptimeMillis() + 20000;
        while (SystemClock.uptimeMillis() < deadline) {
            if ("true".equals(js(webView, "Boolean(" + predicate + ")"))) return;
            Thread.sleep(50);
        }
        fail("WebView condition timed out: " + predicate);
    }

    private static JSONObject geometry(WebView webView) throws Exception {
        String encoded = js(webView, "JSON.stringify((()=>{const b=document.querySelector('.terminal-keyboard').getBoundingClientRect();return{bottom:b.bottom,top:b.top,viewport:window.visualViewport?.height??innerHeight,pageY:scrollY,pageHeight:document.scrollingElement.scrollHeight,innerHeight,rootHeight:document.getElementById('root').getBoundingClientRect().height};})())");
        return new JSONObject((String) new JSONTokener(encoded).nextValue());
    }

    private static void swipe(float x, float from, float to) {
        long down = SystemClock.uptimeMillis();
        for (int step = 0; step <= 8; step++) {
            int action = step == 0 ? MotionEvent.ACTION_DOWN : step == 8 ? MotionEvent.ACTION_UP : MotionEvent.ACTION_MOVE;
            MotionEvent event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, x, from + (to - from) * step / 8, 0);
            InstrumentationRegistry.getInstrumentation().sendPointerSync(event);
            event.recycle();
            SystemClock.sleep(16);
        }
    }

    @Test public void toolbarStaysAboveKeyboardWhileScrolling() throws Exception {
        // Do not close the last Tauri Activity before the runner reports results.
        ActivityScenario<MainActivity> scenario = ActivityScenario.launch(MainActivity.class);
        AtomicBoolean locked = new AtomicBoolean(true);
        scenario.onActivity(activity -> {
            locked.set(((KeyguardManager) activity.getSystemService(Context.KEYGUARD_SERVICE)).isKeyguardLocked());
            activity.getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        });
        assertFalse("Unlock the phone before testing the docked keyboard", locked.get());
        AtomicReference<WebView> reference = new AtomicReference<>();
        long deadline = SystemClock.uptimeMillis() + 20000;
        while (reference.get() == null && SystemClock.uptimeMillis() < deadline) {
            scenario.onActivity(activity -> reference.set(findWebView(activity.getWindow().getDecorView())));
            Thread.sleep(50);
        }
        WebView webView = reference.get();
        assertNotNull(webView);
        waitFor(webView, "document.querySelector('h1')");
        int[] settings = new int[4];
        scenario.onActivity(activity -> {
            settings[0] = webView.getSettings().supportZoom() ? 1 : 0;
            settings[1] = webView.getSettings().getBuiltInZoomControls() ? 1 : 0;
            settings[2] = webView.getSettings().getDisplayZoomControls() ? 1 : 0;
            settings[3] = webView.getSettings().getTextZoom();
        });
        assertArrayEquals(new int[]{0, 0, 0, 100}, settings);
        // Open a transient failed session on localhost:1. No profile/credential
        // is saved, no host key is trusted, and no remote shell is contacted.
        js(webView, "if(!document.querySelector('form'))[...document.querySelectorAll('button')].find(b=>b.textContent.trim()==='New')?.click()");
        waitFor(webView, "document.querySelector('input[placeholder=\"server.example.com\"]')");
        js(webView, "(()=>{const set=(q,v)=>{const e=document.querySelector(q);Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(e,v);e.dispatchEvent(new Event('input',{bubbles:true}));};set('input[placeholder=\"server.example.com\"]','127.0.0.1');set('input[inputmode=\"numeric\"]','1');set('input[placeholder=\"root\"]','keyboard-test');})()");
        js(webView, "document.querySelector('form button[type=submit]').click()");
        waitFor(webView, "document.querySelector('.terminal-keyboard') && document.querySelector('.xterm-helper-textarea')");
        try {
            js(webView, "(()=>{const v=document.querySelector('.xterm-viewport')||document.querySelector('.xterm-scrollable-element');if(v){const spacer=document.createElement('div');spacer.dataset.layoutTest='true';spacer.style.height='3000px';v.appendChild(spacer);}document.querySelector('.xterm-helper-textarea').focus();})()");
            scenario.onActivity(activity -> {
                webView.requestFocus();
                InputMethodManager keyboard = (InputMethodManager) activity.getSystemService(Context.INPUT_METHOD_SERVICE);
                webView.postDelayed(() -> keyboard.showSoftInput(webView, InputMethodManager.SHOW_IMPLICIT), 150);
            });
            AtomicBoolean visible = new AtomicBoolean(false);
            deadline = SystemClock.uptimeMillis() + 15000;
            while (!visible.get() && SystemClock.uptimeMillis() < deadline) {
                scenario.onActivity(activity -> {
                    WindowInsetsCompat insets = ViewCompat.getRootWindowInsets(activity.getWindow().getDecorView());
                    visible.set(insets != null && insets.isVisible(WindowInsetsCompat.Type.ime()));
                });
                Thread.sleep(50);
            }
            assertTrue("Docked keyboard did not open", visible.get());
            waitFor(webView, "Math.abs(document.querySelector('.terminal-keyboard').getBoundingClientRect().bottom-(window.visualViewport?.height??innerHeight))<2");
            JSONObject before = geometry(webView);
            int[] bounds = new int[6];
            scenario.onActivity(activity -> {
                webView.getLocationOnScreen(bounds);
                bounds[2] = webView.getWidth(); bounds[3] = webView.getHeight();
                WindowInsetsCompat insets = ViewCompat.getRootWindowInsets(activity.getWindow().getDecorView());
                bounds[4] = activity.getWindow().getDecorView().getHeight() - insets.getInsets(WindowInsetsCompat.Type.ime()).bottom;
                bounds[5] = insets.getInsets(WindowInsetsCompat.Type.statusBars()).top;
            });
            assertTrue("WebView overlaps the keyboard", bounds[1] + bounds[3] <= bounds[4] + 2);
            assertTrue("WebView overlaps the status bar", bounds[1] >= bounds[5]);
            for (int i = 0; i < 3; i++) swipe(bounds[0] + bounds[2] / 2f, bounds[1] + bounds[3] * .6f, bounds[1] + bounds[3] * .3f);
            JSONObject after = geometry(webView);
            System.out.println("Terminal layout geometry before=" + before + " after=" + after);
            assertEquals("Toolbar moved while scrolling", before.getDouble("bottom"), after.getDouble("bottom"), 2);
            assertTrue(after.getDouble("top") >= 0);
            assertEquals(0, after.getDouble("pageY"), 1);
            assertTrue("Page itself can scroll", after.getDouble("pageHeight") <= after.getDouble("innerHeight") + 1);
            int[] nativeScroll = new int[1];
            scenario.onActivity(activity -> nativeScroll[0] = webView.getScrollY());
            assertEquals("Native WebView panned", 0, nativeScroll[0]);
        } finally {
            js(webView, "document.querySelector('button[aria-label=\"Close tab\"]')?.click()");
            scenario.onActivity(activity -> {
                ((InputMethodManager) activity.getSystemService(Context.INPUT_METHOD_SERVICE)).hideSoftInputFromWindow(webView.getWindowToken(), 0);
                activity.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            });
        }
    }
}
