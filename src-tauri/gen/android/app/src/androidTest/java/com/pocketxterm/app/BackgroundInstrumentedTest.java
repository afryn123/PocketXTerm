package com.pocketxterm.app;

import android.app.NotificationManager;
import android.content.Context;
import android.os.*;
import androidx.lifecycle.Lifecycle;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import java.io.File;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicReference;
import org.json.*;
import org.junit.Test;
import org.junit.BeforeClass;
import org.junit.AfterClass;
import org.junit.runner.RunWith;
import static org.junit.Assert.*;

@RunWith(AndroidJUnit4.class)
public class BackgroundInstrumentedTest {
    private static WebHarness ui;
    @BeforeClass public static void setup() throws Exception { ui = new WebHarness(); }
    @AfterClass public static void finish() throws Exception { LocalBridge.INSTANCE.closeAll(); ui.release(); }
    private final Context context=InstrumentationRegistry.getInstrumentation().getTargetContext();
    private Bundle local(int command,Bundle args) throws Exception {
        CountDownLatch done=new CountDownLatch(1);AtomicReference<Bundle> value=new AtomicReference<>();
        LocalBridge.INSTANCE.request(context,command,args,r->{value.set(r);done.countDown();return kotlin.Unit.INSTANCE;});
        assertTrue("Local Binder timeout",done.await(8,TimeUnit.SECONDS));assertNotNull(value.get());assertTrue(value.get().getBoolean("ok"));return value.get();
    }
    private Bundle args(String id){Bundle b=new Bundle();b.putString("id",id);return b;}
    @Test public void localShellIsIsolatedAndSurvivesUiBackground() throws Exception {
        String id=null;
        try {
            ui.async("window.__TAURI_INTERNALS__.invoke('local_call',{args:{command:1,cols:80,rows:24}}).then(r=>{window.__localTestId=r.id;return r})");
            id=new JSONTokener(ui.js("window.__localTestId")).nextValue().toString();
            int companionUid=context.getPackageManager().getApplicationInfo("com.pocketxterm.local",0).uid;
            assertNotEquals("Shell must not share the vault UID",android.os.Process.myUid(),companionUid);
            String marker="vault-isolation-dummy-"+java.util.UUID.randomUUID();
            File probe=new File(context.getNoBackupFilesDir(),"local-isolation-probe");
            try(java.io.FileOutputStream file=new java.io.FileOutputStream(probe)){file.write(marker.getBytes(StandardCharsets.UTF_8));}
            try {
                Bundle write=args(id);write.putByteArray("data",("printf 'LOCAL_OK\\n'; cat '"+probe.getAbsolutePath()+"' 2>/dev/null || printf 'VAULT_DENIED\\n'; printf 'PTY='; test -t 0 && echo YES; mkdir -p local-test-dir; rmdir local-test-dir\n").getBytes(StandardCharsets.UTF_8));local(2,write);
                StringBuilder output=new StringBuilder();long cursor=0;long deadline=SystemClock.uptimeMillis()+8000;
                while(SystemClock.uptimeMillis()<deadline && !output.toString().contains("PTY=YES")){Bundle read=args(id);read.putLong("cursor",cursor);Bundle result=local(4,read);cursor=result.getLong("cursor");output.append(new String(result.getByteArray("data"),StandardCharsets.UTF_8));SystemClock.sleep(50);}
                assertTrue("Shell did not execute",output.toString().contains("LOCAL_OK"));
                assertTrue("Main app storage was readable",output.toString().contains("VAULT_DENIED"));
                assertFalse("Vault probe leaked",output.toString().contains(marker));
                assertTrue("Local shell needs a real PTY",output.toString().contains("PTY=YES"));
                ui.scenario.moveToState(Lifecycle.State.CREATED);
                Bundle background=args(id);background.putByteArray("data","sleep 1; printf 'BACK''GROUND_OK\\n'\n".getBytes(StandardCharsets.UTF_8));local(2,background);
                SystemClock.sleep(1600);
                assertTrue("Ongoing service notification missing",context.getSystemService(NotificationManager.class).getActiveNotifications().length>0);
                ui.scenario.moveToState(Lifecycle.State.RESUMED);
                Bundle read=args(id);read.putLong("cursor",cursor);String more=new String(local(4,read).getByteArray("data"),StandardCharsets.UTF_8);
                assertTrue("Background shell stopped",more.contains("BACKGROUND_OK"));
                ui.scenario.recreate();ui.attach();
                assertTrue("Session disappeared on recreation",local(7,new Bundle()).getString("sessions").contains(id));
            } finally { assertTrue(probe.delete()); }
        } finally { if(id!=null)local(5,args(id)); }
    }
    @Test public void repeatedLocalOpenCloseReleasesNativeDescriptors() throws Exception {
        try {
            int uid=context.getPackageManager().getApplicationInfo("com.pocketxterm.local",0).uid;
            for(int warm=0;warm<10;warm++){String warmup=local(1,new Bundle()).getString("id");local(5,args(warmup));SystemClock.sleep(120);}
            SystemClock.sleep(2200);System.gc();SystemClock.sleep(200);
            long nativeBefore=Debug.getNativeHeapAllocatedSize();
            long javaBefore=Runtime.getRuntime().totalMemory()-Runtime.getRuntime().freeMemory();
            int before=new File("/proc/self/fd").list().length;
            for(int i=0;i<30;i++){
                Bundle result=local(1,new Bundle());String id=result.getString("id");assertEquals(uid,result.getInt("uid"));local(5,args(id));SystemClock.sleep(120);
            }
            SystemClock.sleep(5200);local(7,new Bundle());System.gc();SystemClock.sleep(200);
            int after=new File("/proc/self/fd").list().length;
            System.out.println("Local shell main-process descriptors: "+before+" -> "+after);
            assertTrue("Descriptor count kept growing: "+before+" -> "+after,after<=before+12);
            long nativeAfter=Debug.getNativeHeapAllocatedSize();
            long javaAfter=Runtime.getRuntime().totalMemory()-Runtime.getRuntime().freeMemory();
            System.out.println("Local lifecycle memory native="+nativeBefore+" -> "+nativeAfter+", java="+javaBefore+" -> "+javaAfter);
            assertTrue("Native heap grew beyond the steady-state bound",nativeAfter-nativeBefore<8L*1024*1024);
            assertTrue("Java heap grew beyond the steady-state bound",javaAfter-javaBefore<16L*1024*1024);
            JSONObject nativeState=new JSONObject(NativeBridge.snapshot());assertEquals(0,nativeState.getInt("local"));
        }finally{LocalBridge.INSTANCE.closeAll();}
    }
}
