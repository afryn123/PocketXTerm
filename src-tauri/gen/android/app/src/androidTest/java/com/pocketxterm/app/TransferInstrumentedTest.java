package com.pocketxterm.app;

import android.app.Notification;
import android.app.NotificationManager;
import android.content.Context;
import android.os.*;
import androidx.lifecycle.Lifecycle;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import java.io.*;
import org.json.*;
import org.junit.Test;
import org.junit.runner.RunWith;
import static org.junit.Assert.*;

@RunWith(AndroidJUnit4.class)
public class TransferInstrumentedTest {
    private final Context context=InstrumentationRegistry.getInstrumentation().getTargetContext();
    private JSONObject job(WebHarness ui,String id) throws Exception {
        JSONArray rows=ui.async("window.__TAURI_INTERNALS__.invoke('transfer_list')").getJSONArray("value");for(int i=0;i<rows.length();i++)if(rows.getJSONObject(i).getString("id").equals(id))return rows.getJSONObject(i);throw new AssertionError("Missing transfer");
    }
    private void file(File path,int chunks) throws Exception {
        path.getParentFile().mkdirs();byte[] data=new byte[65536];for(int i=0;i<data.length;i++)data[i]=(byte)(i%251);
        try(FileOutputStream out=new FileOutputStream(path)){for(int i=0;i<chunks;i++)out.write(data);}
    }
    private String start(WebHarness ui,String profile,String selection) throws Exception {
        JSONObject request=new JSONObject().put("profileId",profile).put("selectionId",selection).put("destination",".").put("auth",JSONObject.NULL);
        return ui.async("window.__TAURI_INTERNALS__.invoke('transfer_start',{request:"+request+"})").getString("value");
    }
    private void removeFixture(File file) { if(file.isDirectory()){File[] children=file.listFiles();if(children!=null)for(File child:children)removeFixture(child);}assertTrue(file.delete()); }
    @Test public void sftpFolderBackgroundAndNotificationCancellation() throws Exception {
        WebHarness ui=new WebHarness();String profile=null;String shell=null;boolean createdTrust=false;java.util.List<String> ownJobs=new java.util.ArrayList<>();
        File fixture=new File(context.getCacheDir(),"sftp-instrumented-"+java.util.UUID.randomUUID());fixture.mkdirs();
        try {
            String fingerprint=InstrumentationRegistry.getArguments().getString("fingerprint");assertNotNull("Pass the localhost fixture fingerprint",fingerprint);
            profile=ui.async("window.__TAURI_INTERNALS__.invoke('saved_save',{request:{name:'SFTP dummy test',host:'127.0.0.1',port:22222,username:'pocket-test',auth:{type:'password',password:'dummy-test-password'},rememberCredentials:true}})").getJSONObject("value").getString("id");
            String quoted=JSONObject.quote(profile);
            JSONObject connected=ui.async("(async()=>{const t=window.__TAURI_INTERNALS__;window.__sftpHost=null;const events=t.transformCallback(r=>{if(r.message?.type==='hostKeyUnknown')window.__sftpHost=r.message;});const output=t.transformCallback(()=>{});return await t.invoke('saved_connect',{request:{id:"+quoted+",cols:80,rows:24,auth:null},events:'__CHANNEL__:'+events,output:'__CHANNEL__:'+output});})()");
            shell=connected.getString("value");
            String hasPrompt=ui.js("Boolean(window.__sftpHost)");
            // The fixture key changes every server run. Use only the disposable
            // localhost endpoint; real saved server entries are never touched.
            ui.waitFor("window.__sftpHost || document.querySelector('header')");
            for(int i=0;i<100 && !"true".equals(hasPrompt);i++){SystemClock.sleep(50);hasPrompt=ui.js("Boolean(window.__sftpHost)");}
            if("true".equals(hasPrompt)) {
                assertEquals(JSONObject.quote(fingerprint),ui.js("window.__sftpHost.key.fingerprint"));
                ui.async("window.__TAURI_INTERNALS__.invoke('ssh_host_key_respond',{sessionId:"+JSONObject.quote(shell)+",accept:true})");
                createdTrust=true;
            }
            // Wait for authentication before starting a separate SFTP connection.
            SystemClock.sleep(500);
            String folder="folder-"+java.util.UUID.randomUUID();
            file(new File(fixture,folder+"/one.bin"),8);file(new File(fixture,folder+"/nested/two.bin"),8);file(new File(fixture,folder+"/nested/three.bin"),8);
            Context sources=TestDocuments.context(context,fixture);
            String selection=FileSources.INSTANCE.add(sources,TestDocuments.uri(folder,true),true).getString("id");
            String transfer=start(ui,profile,selection);ownJobs.add(transfer);
            ui.scenario.moveToState(Lifecycle.State.CREATED);SystemClock.sleep(1500);ui.scenario.moveToState(Lifecycle.State.RESUMED);
            JSONObject result=null;long deadline=SystemClock.uptimeMillis()+30000;
            while(SystemClock.uptimeMillis()<deadline){result=job(ui,transfer);if(!java.util.Arrays.asList("queued","connecting","transferring","cancelling").contains(result.getString("state")))break;SystemClock.sleep(100);}
            assertNotNull(result);assertEquals(result.toString(),"completed",result.getString("state"));assertEquals(3,result.getInt("filesDone"));assertEquals(24L*65536,result.getLong("bytesSent"));assertTrue(result.isNull("partial"));
            // Cancellation from the real Android notification PendingIntent.
            String large="cancel-"+java.util.UUID.randomUUID()+".bin";file(new File(fixture,large),1024);
            selection=FileSources.INSTANCE.add(sources,TestDocuments.uri(large,false),false).getString("id");
            transfer=start(ui,profile,selection);ownJobs.add(transfer);boolean cancelled=false;deadline=SystemClock.uptimeMillis()+15000;
            while(SystemClock.uptimeMillis()<deadline && !cancelled){
                JSONObject current=job(ui,transfer);
                if(current.getLong("bytesSent")>0)for(android.service.notification.StatusBarNotification notification:context.getSystemService(NotificationManager.class).getActiveNotifications()){
                    if(notification.getId()!=2000+(transfer.hashCode()&0x3fffffff))continue;
                    Notification.Action[] actions=notification.getNotification().actions;if(actions!=null)for(Notification.Action action:actions)if("Cancel".contentEquals(action.title)){action.actionIntent.send();cancelled=true;break;}
                }
                SystemClock.sleep(100);
            }
            assertTrue("Transfer cancellation notification missing",cancelled);
            deadline=SystemClock.uptimeMillis()+15000;
            do { result=job(ui,transfer);if("cancelled".equals(result.getString("state")))break;SystemClock.sleep(100); } while(SystemClock.uptimeMillis()<deadline);
            assertEquals(result.toString(),"cancelled",result.getString("state"));assertTrue("Partial was not cleaned",result.isNull("partial"));
            assertTrue("Interactive SSH session was closed by transfer cancellation",ui.async("window.__TAURI_INTERNALS__.invoke('session_list')").getJSONArray("value").length()>0);
            // A provider may return a pipe that never produces data. Repeated
            // cancellation must release its read worker, not exhaust both slots.
            file(new File(fixture,"blocked.bin"),0);
            for(int attempt=0;attempt<3;attempt++) {
                selection=FileSources.INSTANCE.add(sources,TestDocuments.uri("blocked.bin",false),false).getString("id");
                transfer=start(ui,profile,selection);ownJobs.add(transfer);deadline=SystemClock.uptimeMillis()+10000;
                do {result=job(ui,transfer);if("Streaming selected file".equals(result.optString("message")))break;SystemClock.sleep(50);}while(SystemClock.uptimeMillis()<deadline);
                assertEquals(result.toString(),"Streaming selected file",result.optString("message"));
                long cancelling=SystemClock.uptimeMillis();ui.async("window.__TAURI_INTERNALS__.invoke('transfer_cancel',{id:"+JSONObject.quote(transfer)+"})");
                do {result=job(ui,transfer);if(result.optBoolean("finalized"))break;SystemClock.sleep(50);}while(SystemClock.uptimeMillis()-cancelling<5000);
                assertTrue("Blocked provider cancellation hung",result.optBoolean("finalized"));assertEquals("cancelled",result.getString("state"));assertTrue(result.isNull("partial"));
            }
            TestDocuments.closePipes();
            String finalFile="after-cancel-"+java.util.UUID.randomUUID()+".bin";file(new File(fixture,finalFile),1);
            selection=FileSources.INSTANCE.add(sources,TestDocuments.uri(finalFile,false),false).getString("id");transfer=start(ui,profile,selection);ownJobs.add(transfer);deadline=SystemClock.uptimeMillis()+10000;
            do {result=job(ui,transfer);if(result.optBoolean("finalized"))break;SystemClock.sleep(50);}while(SystemClock.uptimeMillis()<deadline);
            assertEquals("Read workers were not released: "+result,"completed",result.getString("state"));assertEquals(65536,result.getLong("bytesSent"));
        } finally {
            TestDocuments.closePipes();
            for(String jobId:ownJobs) {
                ui.async("window.__TAURI_INTERNALS__.invoke('transfer_cancel',{id:"+JSONObject.quote(jobId)+"})");
                JSONObject last=null;long cleanupDeadline=SystemClock.uptimeMillis()+15000;
                do {last=job(ui,jobId);if(last.optBoolean("finalized"))break;SystemClock.sleep(100);}while(SystemClock.uptimeMillis()<cleanupDeadline);
                if(last!=null&&!last.isNull("partial")) {
                    ui.async("window.__TAURI_INTERNALS__.invoke('transfer_cleanup',{id:"+JSONObject.quote(jobId)+",auth:null})");
                    cleanupDeadline=SystemClock.uptimeMillis()+15000;
                    do {last=job(ui,jobId);if(last.optBoolean("finalized"))break;SystemClock.sleep(100);}while(SystemClock.uptimeMillis()<cleanupDeadline);
                }
                if(last!=null&&last.optBoolean("finalized")&&last.isNull("partial"))ui.async("window.__TAURI_INTERNALS__.invoke('transfer_forget',{id:"+JSONObject.quote(jobId)+"})");
            }
            if(shell!=null)ui.async("window.__TAURI_INTERNALS__.invoke('ssh_disconnect',{sessionId:"+JSONObject.quote(shell)+"}).catch(()=>null)");
            if(profile!=null)ui.async("window.__TAURI_INTERNALS__.invoke('saved_delete',{id:"+JSONObject.quote(profile)+"})");
            if(createdTrust){
                StringBuilder id=new StringBuilder();for(byte b:java.security.MessageDigest.getInstance("SHA-256").digest(("127.0.0.1"+(char)0+"22222").getBytes(java.nio.charset.StandardCharsets.UTF_8)))id.append(String.format(java.util.Locale.ROOT,"%02x",b&255));
                File dbFile=new File(context.getNoBackupFilesDir(),"connection-vault/connections.sqlite3");
                try(android.database.sqlite.SQLiteDatabase db=android.database.sqlite.SQLiteDatabase.openDatabase(dbFile.getAbsolutePath(),null,android.database.sqlite.SQLiteDatabase.OPEN_READWRITE)){db.delete("trusted_hosts","id=?",new String[]{id.toString()});}
            }
            removeFixture(fixture);ui.release();
        }
    }
}
