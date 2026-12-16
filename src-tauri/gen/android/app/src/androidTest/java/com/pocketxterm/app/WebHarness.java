package com.pocketxterm.app;

import android.os.SystemClock;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.webkit.JavascriptInterface;
import android.webkit.WebView;
import androidx.test.core.app.ActivityScenario;
import androidx.test.platform.app.InstrumentationRegistry;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicReference;
import org.json.*;
import static org.junit.Assert.*;

/** Test-only bridge; not packaged into the app. All scripts use dummy data. */
public class WebHarness {
    final ActivityScenario<MainActivity> scenario;
    WebView web;
    public static class Reply {
        volatile CountDownLatch ready;
        volatile String value;
        @JavascriptInterface public void complete(String value) { this.value = value; if (ready != null) ready.countDown(); }
    }
    private final Reply reply = new Reply();
    WebHarness() throws Exception {
        scenario = ActivityScenario.launch(MainActivity.class);
        attach();
    }
    static WebView find(View view) {
        if (view instanceof WebView) return (WebView) view;
        if (view instanceof ViewGroup) { ViewGroup group = (ViewGroup)view; for(int i=0;i<group.getChildCount();i++){ WebView found=find(group.getChildAt(i));if(found!=null)return found; } }
        return null;
    }
    void attach() throws Exception {
        AtomicReference<WebView> found = new AtomicReference<>();
        long deadline = SystemClock.uptimeMillis()+20000;
        while(found.get()==null && SystemClock.uptimeMillis()<deadline){ scenario.onActivity(a->{a.getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);found.set(find(a.getWindow().getDecorView()));});SystemClock.sleep(50); }
        web=found.get(); assertNotNull("WebView missing",web);
        InstrumentationRegistry.getInstrumentation().runOnMainSync(()->{
            web.addJavascriptInterface(reply,"__workTest");
            // Android injects newly added Java interfaces on the next load.
            // A warm/recreated WebView may already have loaded before we attach.
            web.reload();
        });
        waitFor("Boolean(window.__TAURI_INTERNALS__ && window.__workTest && document.getElementById('root')?.children.length)");
    }
    String js(String script) throws Exception {
        CountDownLatch done=new CountDownLatch(1);AtomicReference<String> value=new AtomicReference<>();
        InstrumentationRegistry.getInstrumentation().runOnMainSync(()->web.evaluateJavascript(script,r->{value.set(r);done.countDown();}));
        assertTrue("JS response timeout",done.await(5,TimeUnit.SECONDS));return value.get();
    }
    JSONObject async(String expression) throws Exception {
        reply.value=null;reply.ready=new CountDownLatch(1);
        js("(async()=>{try{const value=await ("+expression+");window.__workTest.complete(JSON.stringify({value}));}catch(e){window.__workTest.complete(JSON.stringify({error:typeof e==='object'?e.message:String(e)}));}})()");
        assertTrue("Native IPC timeout",reply.ready.await(20,TimeUnit.SECONDS));
        JSONObject result=new JSONObject(reply.value);assertFalse("Native IPC error: "+result.optString("error"),result.has("error"));return result;
    }
    void waitFor(String predicate) throws Exception {
        long deadline=SystemClock.uptimeMillis()+20000;
        while(SystemClock.uptimeMillis()<deadline){if("true".equals(js("Boolean("+predicate+")")))return;SystemClock.sleep(50);}
        fail("Web condition timed out: "+predicate);
    }
    void release() throws Exception {
        InstrumentationRegistry.getInstrumentation().runOnMainSync(()->web.removeJavascriptInterface("__workTest"));
        scenario.onActivity(a->a.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON));
        // Finishing Tauri's last idle Activity exits its process before JUnit reports.
    }
}
