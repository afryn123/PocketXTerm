package com.pocketxterm.app;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.SystemClock;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import app.tauri.plugin.Invoke;
import java.lang.reflect.Constructor;
import java.util.Arrays;
import java.util.concurrent.*;
import java.util.concurrent.atomic.*;
import kotlin.Unit;
import kotlin.jvm.functions.Function2;
import org.json.*;
import org.junit.*;
import org.junit.runner.RunWith;
import static org.junit.Assert.*;

/** Never trusts a new live host key or uses real credentials/tokens. */
@RunWith(AndroidJUnit4.class)
public class CloudflareInstrumentedTest {
    private static WebHarness ui;
    @BeforeClass public static void setup() throws Exception { ui=new WebHarness(); }
    @AfterClass public static void finish() throws Exception { ui.release(); }

    @Test public void liveTunnelReachesSshWithoutUsableCredentials() throws Exception {
        String host=InstrumentationRegistry.getArguments().getString("hostname");assertNotNull("Pass an authorized public test hostname",host);
        String profile=null,session=null;
        try {
            JSONObject request=new JSONObject().put("name","Cloudflare dummy route test").put("host",host).put("port",22).put("username","dummy-no-auth")
                .put("transport","cloudflareAccess").put("rememberCredentials",true).put("auth",new JSONObject().put("type","privateKey").put("privateKey","DUMMY_CF_INVALID_KEY_173"));
            JSONObject saved=ui.async("window.__TAURI_INTERNALS__.invoke('saved_save',{request:"+request+"})").getJSONObject("value");
            profile=saved.getString("id");assertEquals("cloudflareAccess",saved.getString("transport"));assertFalse(saved.has("auth"));
            session=ui.async("(async()=>{const t=window.__TAURI_INTERNALS__;window.__cfEvents=[];const ev=t.transformCallback(r=>{if(r.message)window.__cfEvents.push(r.message)});const out=t.transformCallback(()=>{});return await t.invoke('saved_connect',{request:{id:"+JSONObject.quote(profile)+",cols:80,rows:24,auth:null},events:'__CHANNEL__:'+ev,output:'__CHANNEL__:'+out});})()").getString("value");
            ui.waitFor("window.__cfEvents.some(e=>e.type==='hostKeyUnknown'||e.type==='state'&&e.state==='failed')");
            // Existing user trust is preserved. For an already trusted host the
            // invalid private key fails local parsing before any auth request.
            assertEquals("SSH over WSS did not reach host verification: "+ui.js("JSON.stringify(window.__cfEvents.filter(e=>e.type==='state'))"),"true",ui.js("window.__cfEvents.some(e=>e.type==='hostKeyUnknown'||e.type==='state'&&e.state==='failed'&&/private key/i.test(e.message||''))"));
            assertEquals("No test may establish an authenticated shell","false",ui.js("window.__cfEvents.some(e=>e.type==='state'&&e.state==='connected')"));
            ui.async("window.__TAURI_INTERNALS__.invoke('ssh_disconnect',{sessionId:"+JSONObject.quote(session)+"}).catch(e=>{if(e.kind!=='sessionNotFound')throw e;})");
            ui.waitFor("window.__cfEvents.some(e=>e.type==='state'&&(e.state==='failed'||e.state==='closed'))");
            JSONArray statuses=ui.async("window.__TAURI_INTERNALS__.invoke('cloudflare_status')").getJSONArray("value");
            for(int i=0;i<statuses.length();i++){JSONObject row=statuses.getJSONObject(i);for(String forbidden:new String[]{"jwt","token","cookie","password","privateKey"})assertFalse(row.has(forbidden));}
        } finally {
            if(session!=null)ui.async("window.__TAURI_INTERNALS__.invoke('ssh_disconnect',{sessionId:"+JSONObject.quote(session)+"}).catch(()=>null)");
            if(profile!=null)ui.async("window.__TAURI_INTERNALS__.invoke('saved_delete',{id:"+JSONObject.quote(profile)+"})");
        }
    }

    private void platform(CloudflarePlatformPlugin plugin,String command,JSONObject args,boolean contextual,boolean success) throws Exception {
        CountDownLatch done=new CountDownLatch(1);AtomicLong result=new AtomicLong();
        Function2<Long,String,Unit> callback=(id,data)->{result.set(id);done.countDown();return Unit.INSTANCE;};
        Object mapper=Class.forName("com.fasterxml.jackson.databind.ObjectMapper").getConstructor().newInstance();
        Constructor<?> constructor=Arrays.stream(Invoke.class.getDeclaredConstructors()).filter(c->c.getParameterCount()==8).findFirst().orElseThrow(AssertionError::new);constructor.setAccessible(true);
        AtomicReference<Activity> origin=new AtomicReference<>();ui.scenario.onActivity(origin::set);
        Invoke invoke=(Invoke)constructor.newInstance(1L,command,10L,11L,callback,args.toString(),mapper,contextual?origin.get():null);
        if(command.equals("browser"))plugin.browser(invoke);else plugin.warp(invoke);
        assertTrue("Native platform response timeout",done.await(5,TimeUnit.SECONDS));assertEquals(success?10:11,result.get());
    }
    @Test public void warpRequiresVpnBeforeOpeningPrivateTcp() throws Exception {
        android.content.Context context=InstrumentationRegistry.getInstrumentation().getTargetContext();
        android.net.ConnectivityManager network=context.getSystemService(android.net.ConnectivityManager.class);
        android.net.NetworkCapabilities capabilities=network.getNetworkCapabilities(network.getActiveNetwork());
        boolean vpn=capabilities!=null&&capabilities.hasTransport(android.net.NetworkCapabilities.TRANSPORT_VPN);
        String id=ui.async("(async()=>{const t=window.__TAURI_INTERNALS__;window.__warpEvents=[];const ev=t.transformCallback(r=>{if(r.message)window.__warpEvents.push(r.message)});const out=t.transformCallback(()=>{});return await t.invoke('ssh_connect',{params:{host:'127.0.0.1',port:1,username:'dummy',auth:{type:'password',password:'DUMMY_WARP_NEVER_SENT'},cols:80,rows:24,transport:'warp'},events:'__CHANNEL__:'+ev,output:'__CHANNEL__:'+out});})()").getString("value");
        try {
            ui.waitFor("window.__warpEvents.some(e=>e.type==='state'&&e.state==='failed')");
            if(!vpn)assertEquals("WARP silently used direct TCP without VPN","true",ui.js("window.__warpEvents.some(e=>e.message?.includes('activate Cloudflare One Client'))"));
        }finally{ui.async("window.__TAURI_INTERNALS__.invoke('ssh_disconnect',{sessionId:"+JSONObject.quote(id)+"}).catch(()=>null)");}
    }
    @Test public void browserAndWarpLaunchOnlyThroughNativeValidatedCommands() throws Exception {
        AtomicReference<CloudflarePlatformPlugin> plugin=new AtomicReference<>();ui.scenario.onActivity(a->plugin.set(new CloudflarePlatformPlugin(a)));
        AtomicReference<Intent> launched=new AtomicReference<>();Instrumentation instrumentation=InstrumentationRegistry.getInstrumentation();
        Instrumentation.ActivityMonitor monitor=new Instrumentation.ActivityMonitor(){@Override public Instrumentation.ActivityResult onStartActivity(Intent intent){launched.set(intent);return new Instrumentation.ActivityResult(Activity.RESULT_CANCELED,null);}};
        instrumentation.addMonitor(monitor);
        try {
            JSONObject args=new JSONObject().put("url","https://login-test.example.com/cdn-cgi/access/cli?public=dummy");
            platform(plugin.get(),"browser",args,true,false);assertNull("WebView-origin command opened a browser",launched.get());
            platform(plugin.get(),"browser",new JSONObject().put("url","http://evil.example.com/"),false,false);assertNull(launched.get());
            platform(plugin.get(),"browser",args,false,true);assertNotNull(launched.get());assertEquals(Intent.ACTION_VIEW,launched.get().getAction());
            assertEquals("https",launched.get().getData().getScheme());
            launched.set(null);platform(plugin.get(),"warp",new JSONObject(),false,true);assertNotNull("WARP/VPN settings did not open",launched.get());
        } finally {instrumentation.removeMonitor(monitor);}
    }
}
