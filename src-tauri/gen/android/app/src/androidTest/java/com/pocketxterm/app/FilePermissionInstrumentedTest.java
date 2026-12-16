package com.pocketxterm.app;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.*;
import android.content.pm.PackageInfo;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import java.util.Arrays;
import java.util.concurrent.atomic.AtomicReference;
import org.junit.Test;
import org.junit.runner.RunWith;
import static org.junit.Assert.*;

@RunWith(AndroidJUnit4.class)
public class FilePermissionInstrumentedTest {
    @Test public void selectedTreeLeaseAndDescriptorsAreReleased() throws Exception {
        Context target=InstrumentationRegistry.getInstrumentation().getTargetContext();
        java.io.File root=new java.io.File(target.getCacheDir(),"picker-test-"+java.util.UUID.randomUUID());
        java.io.File folder=new java.io.File(root,"chosen");assertTrue(folder.mkdirs());
        java.io.File file=new java.io.File(folder,"dummy.txt");
        try(java.io.FileOutputStream out=new java.io.FileOutputStream(file)){out.write(new byte[]{1,2,3});}
        String id=null;String owner=java.util.UUID.randomUUID().toString();
        try {
            Context source=TestDocuments.context(target,root);
            id=FileSources.INSTANCE.add(source,TestDocuments.uri("chosen",true),true).getString("id");
            FileSources.INSTANCE.claim(id,owner);
            try { FileSources.INSTANCE.claim(id,"wrong-owner");fail("Duplicate claim succeeded"); }catch(IllegalStateException expected){}
            FileSources.INSTANCE.release(id,null); // UI cannot release a claimed source.
            assertEquals("directory",FileSources.INSTANCE.next(id,owner).getString("kind"));
            app.tauri.plugin.JSObject item=FileSources.INSTANCE.next(id,owner);
            assertEquals("chosen/dummy.txt",item.getString("relative"));
            try(android.os.ParcelFileDescriptor fd=android.os.ParcelFileDescriptor.adoptFd(item.getInt("fd"));java.io.FileInputStream input=new java.io.FileInputStream(fd.getFileDescriptor())){assertEquals(1,input.read());}
            assertEquals("end",FileSources.INSTANCE.next(id,owner).getString("kind"));
        }finally{if(id!=null)FileSources.INSTANCE.release(id,owner);assertTrue(file.delete());assertTrue(folder.delete());assertTrue(root.delete());}
    }
    @Test public void pickerRequestsOnlySelectedContentReadAccess() throws Exception {
        WebHarness ui=new WebHarness();
        AtomicReference<Intent> launched=new AtomicReference<>();
        Instrumentation instrument=InstrumentationRegistry.getInstrumentation();
        Instrumentation.ActivityMonitor monitor=new Instrumentation.ActivityMonitor(){
            @Override public Instrumentation.ActivityResult onStartActivity(Intent intent){
                if(Intent.ACTION_OPEN_DOCUMENT.equals(intent.getAction()) || Intent.ACTION_OPEN_DOCUMENT_TREE.equals(intent.getAction())){launched.set(intent);return new Instrumentation.ActivityResult(Activity.RESULT_CANCELED,null);}return null;
            }
        };
        instrument.addMonitor(monitor);
        try {
            Context context=instrument.getTargetContext();
            PackageInfo info=context.getPackageManager().getPackageInfo(context.getPackageName(),android.content.pm.PackageManager.GET_PERMISSIONS);
            for(String permission: info.requestedPermissions) assertFalse("Broad storage permission: "+permission,Arrays.asList("android.permission.MANAGE_EXTERNAL_STORAGE","android.permission.WRITE_EXTERNAL_STORAGE","android.permission.READ_EXTERNAL_STORAGE").contains(permission));
            for(boolean directory:new boolean[]{false,true}){
                launched.set(null);
                assertTrue(ui.async("window.__TAURI_INTERNALS__.invoke('file_pick',{directory:"+directory+"})").getJSONObject("value").getBoolean("cancelled"));
                Intent intent=launched.get();assertNotNull(intent);
                assertEquals(directory?Intent.ACTION_OPEN_DOCUMENT_TREE:Intent.ACTION_OPEN_DOCUMENT,intent.getAction());
                assertTrue((intent.getFlags() & Intent.FLAG_GRANT_READ_URI_PERMISSION)!=0);
                assertTrue((intent.getFlags() & Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)!=0);
                assertEquals(0,intent.getFlags() & Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            }
        }finally{instrument.removeMonitor(monitor);ui.release();}
    }
}
