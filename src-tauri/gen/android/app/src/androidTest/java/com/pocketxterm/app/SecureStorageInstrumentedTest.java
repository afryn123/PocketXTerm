package com.pocketxterm.app;

import android.app.Activity;
import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;
import android.util.Base64;
import android.view.View;
import android.view.ViewGroup;
import android.webkit.JavascriptInterface;
import android.webkit.WebView;
import androidx.test.core.app.ActivityScenario;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import app.tauri.plugin.Invoke;
import java.io.File;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicLong;
import java.util.concurrent.atomic.AtomicReference;
import kotlin.Unit;
import kotlin.jvm.functions.Function2;
import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import static org.junit.Assert.*;

/** All payloads are dummy data. Never delete an existing app key or user profile. */
@RunWith(AndroidJUnit4.class)
public class SecureStorageInstrumentedTest {
    private final Context context = InstrumentationRegistry.getInstrumentation().getTargetContext();

    private Activity storageActivity() {
        AtomicReference<Activity> reference = new AtomicReference<>();
        InstrumentationRegistry.getInstrumentation().runOnMainSync(() -> reference.set(new AppPluginActivity(context)));
        return reference.get();
    }

    private SecureStoragePlugin storagePlugin() {
        AtomicReference<SecureStoragePlugin> reference=new AtomicReference<>();
        InstrumentationRegistry.getInstrumentation().runOnMainSync(()->reference.set(new SecureStoragePlugin(new AppPluginActivity(context))));
        return reference.get();
    }

    private JSONObject nativeCall(SecureStoragePlugin plugin, String command, JSONObject args,
                                  boolean contextual, boolean success) throws Exception {
        CountDownLatch ready = new CountDownLatch(1);
        AtomicLong responseId = new AtomicLong();
        AtomicReference<String> response = new AtomicReference<>();
        Function2<Long, String, Unit> callback = (id, data) -> {
            responseId.set(id); response.set(data); ready.countDown(); return Unit.INSTANCE;
        };
        Object mapper = Class.forName("com.fasterxml.jackson.databind.ObjectMapper").getConstructor().newInstance();
        Constructor<?> constructor = Arrays.stream(Invoke.class.getDeclaredConstructors())
            .filter(c -> c.getParameterCount() == 8).findFirst().orElseThrow(AssertionError::new);
        constructor.setAccessible(true);
        Invoke invoke = (Invoke) constructor.newInstance(1L, command, 10L, 11L, callback,
            args.toString(), mapper, contextual ? storageActivity() : null);
        switch (command) {
            case "seal": plugin.seal(invoke); break;
            case "open": plugin.open(invoke); break;
            case "storageDirectory": plugin.storageDirectory(invoke); break;
            default: throw new AssertionError("Unknown test command");
        }
        assertTrue("Native response timed out", ready.await(20, TimeUnit.SECONDS));
        assertEquals("Unexpected native response status", success ? 10L : 11L, responseId.get());
        return new JSONObject(response.get());
    }

    private void close(SecureStoragePlugin plugin) throws Exception {
        Field worker = SecureStoragePlugin.class.getDeclaredField("worker");
        worker.setAccessible(true);
        ((ExecutorService) worker.get(plugin)).shutdownNow();
    }

    @Test public void keystoreRejectsTamperingAndWebViewAccess() throws Exception {
        SecureStoragePlugin plugin = storagePlugin();
        try {
            String id = "credential:instrumented-" + UUID.randomUUID();
            String secret = "dummy-device-credential-7cfe8f";
            JSONObject input = new JSONObject().put("context", id).put("data", secret);
            String first = nativeCall(plugin, "seal", input, false, true).getString("data");
            String second = nativeCall(plugin, "seal", input, false, true).getString("data");
            assertNotEquals("Encryption must use fresh random IVs", first, second);
            assertFalse(first.contains(secret));
            assertEquals(secret, nativeCall(plugin, "open", new JSONObject().put("context", id).put("data", first), false, true).getString("data"));
            byte[] changed = Base64.decode(first, Base64.NO_WRAP);
            changed[changed.length - 1] ^= 1;
            nativeCall(plugin, "open", new JSONObject().put("context", id).put("data", Base64.encodeToString(changed, Base64.NO_WRAP)), false, false);
            nativeCall(plugin, "open", new JSONObject().put("context", id + "-other").put("data", first), false, false);
            for (String command : new String[]{"seal", "open", "storageDirectory"}) {
                nativeCall(plugin, command, input, true, false);
            }
        } finally { close(plugin); }
    }

    @Test public void databaseDirectoryIsPrivateAndBackupsAreDisabled() throws Exception {
        SecureStoragePlugin plugin = storagePlugin();
        try {
            File directory = new File(nativeCall(plugin, "storageDirectory", new JSONObject(), false, true).getString("path"));
            assertEquals(context.getNoBackupFilesDir().getCanonicalFile(), directory.getParentFile().getCanonicalFile());
            assertEquals(0, context.getApplicationInfo().flags & ApplicationInfo.FLAG_ALLOW_BACKUP);
            assertNotEquals(0, context.getResources().getIdentifier("data_extraction_rules", "xml", context.getPackageName()));
        } finally { close(plugin); }
    }

    private static WebView findWebView(View view) {
        if (view instanceof WebView) return (WebView) view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                WebView result = findWebView(group.getChildAt(i));
                if (result != null) return result;
            }
        }
        return null;
    }

    public static final class ResultBridge {
        volatile CountDownLatch ready = new CountDownLatch(1);
        volatile String data;
        @JavascriptInterface public void complete(String value) { data = value; ready.countDown(); }
        void reset() { data = null; ready = new CountDownLatch(1); }
        JSONObject result() throws Exception {
            assertTrue("Native IPC test timed out", ready.await(30, TimeUnit.SECONDS));
            JSONObject result = new JSONObject(data);
            assertFalse("Native IPC returned an error", result.has("error"));
            return result;
        }
    }

    private void evaluate(WebView webView, String script) {
        InstrumentationRegistry.getInstrumentation().runOnMainSync(() -> webView.evaluateJavascript(script, null));
    }

    @Test public void savedConnectionUsesEncryptedSqliteAndNativeOnlyReconnect() throws Exception {
        String secret = "dummy-integration-password-bc0e12";
        String id = null;
        ResultBridge bridge = new ResultBridge();
        // Finishing Tauri's last activity exits the native event loop and kills
        // the instrumentation process before JUnit can report its results.
        // The runner owns process teardown; remove the test bridge ourselves.
        ActivityScenario<MainActivity> scenario = ActivityScenario.launch(MainActivity.class);
        {
            AtomicReference<WebView> reference = new AtomicReference<>();
            // Android resumes the Activity before Rust has attached its WebView.
            for (int attempt = 0; attempt < 400 && reference.get() == null; attempt++) {
                scenario.onActivity(activity -> reference.set(findWebView(activity.getWindow().getDecorView())));
                if (reference.get() == null) Thread.sleep(50);
            }
            WebView webView = reference.get();
            assertNotNull("Tauri WebView did not become ready", webView);
            scenario.onActivity(activity -> {
                webView.addJavascriptInterface(bridge, "__vaultInstrumentedTest");
                webView.reload();
            });
            // A JS polling loop started on about:blank is discarded by initial
            // navigation. Poll from the test thread instead, across navigations.
            AtomicReference<String> pageReady = new AtomicReference<>("false");
            for (int attempt = 0; attempt < 400 && !"true".equals(pageReady.get()); attempt++) {
                CountDownLatch checked = new CountDownLatch(1);
                InstrumentationRegistry.getInstrumentation().runOnMainSync(() -> webView.evaluateJavascript(
                    "Boolean(window.__vaultInstrumentedTest && window.__TAURI_INTERNALS__)",
                    value -> { pageReady.set(value); checked.countDown(); }));
                checked.await(1, TimeUnit.SECONDS);
                if (!"true".equals(pageReady.get())) Thread.sleep(50);
            }
            assertEquals("Tauri page and test bridge did not become ready", "true", pageReady.get());
            try {
                evaluate(webView, "(async()=>{try{const p=await window.__TAURI_INTERNALS__.invoke('saved_save',{request:{name:'Instrumented storage test',host:'127.0.0.1',port:1,username:'dummy',auth:{type:'password',password:'" + secret + "'},rememberCredentials:true}});window.__vaultInstrumentedTest.complete(JSON.stringify({id:p.id,safe:!('auth' in p)&&!('password' in p)&&!JSON.stringify(p).includes('" + secret + "')}));}catch(e){window.__vaultInstrumentedTest.complete('{\"error\":true}');}})()");
                JSONObject saved = bridge.result();
                id = saved.getString("id");
                assertTrue(saved.getBoolean("safe"));
                File dbFile = new File(context.getNoBackupFilesDir(), "connection-vault/connections.sqlite3");
                String sealedCredential;
                try (SQLiteDatabase database = SQLiteDatabase.openDatabase(dbFile.getAbsolutePath(), null, SQLiteDatabase.OPEN_READONLY);
                     Cursor row = database.rawQuery("SELECT payload, credentials FROM saved_connections WHERE id = ?", new String[]{id})) {
                    assertTrue(row.moveToFirst());
                    assertFalse(new String(row.getBlob(0), StandardCharsets.ISO_8859_1).contains(secret));
                    assertFalse(new String(row.getBlob(1), StandardCharsets.ISO_8859_1).contains(secret));
                    sealedCredential = new String(row.getBlob(1), StandardCharsets.UTF_8);
                }
                bridge.reset();
                String quotedId = JSONObject.quote(id);
                evaluate(webView, "(async()=>{try{const t=window.__TAURI_INTERNALS__;const before=await t.invoke('saved_list');const metadata=before.find(p=>p.id===" + quotedId + ");let blocked=false;try{await t.invoke('plugin:connection-vault|open',{context:'credential:'+" + quotedId + ",data:" + JSONObject.quote(sealedCredential) + "});}catch(e){blocked=true;}const ev=t.transformCallback(()=>{});const out=t.transformCallback(()=>{});const session=await t.invoke('saved_connect',{request:{id:" + quotedId + ",cols:80,rows:24,auth:null},events:'__CHANNEL__:'+ev,output:'__CHANNEL__:'+out});try{await t.invoke('ssh_disconnect',{sessionId:session});}catch(e){}const after=await t.invoke('saved_list');window.__vaultInstrumentedTest.complete(JSON.stringify({listed:!!metadata,safe:!JSON.stringify(metadata).includes('" + secret + "'),jsDecryptBlocked:blocked,oneTap:typeof session==='string',history:after.find(p=>p.id===" + quotedId + ").lastUsedAt!==null}));}catch(e){window.__vaultInstrumentedTest.complete('{\"error\":true}');}})()");
                JSONObject result = bridge.result();
                for (String flag : new String[]{"listed", "safe", "jsDecryptBlocked", "oneTap", "history"}) assertTrue(flag, result.getBoolean(flag));
            } finally {
                if (id != null) {
                    bridge.reset();
                    evaluate(webView, "window.__TAURI_INTERNALS__.invoke('saved_delete',{id:" + JSONObject.quote(id) + "}).then(()=>window.__vaultInstrumentedTest.complete('{}')).catch(()=>window.__vaultInstrumentedTest.complete('{\"error\":true}'))");
                    bridge.result();
                }
                InstrumentationRegistry.getInstrumentation().runOnMainSync(() -> webView.removeJavascriptInterface("__vaultInstrumentedTest"));
            }
        }
    }
}
