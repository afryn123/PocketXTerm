package com.pocketxterm.local;

import android.content.Context;
import android.os.SystemClock;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import androidx.test.platform.app.InstrumentationRegistry;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import org.junit.Test;
import org.junit.runner.RunWith;
import static org.junit.Assert.*;

@RunWith(AndroidJUnit4.class)
public class IsolationInstrumentedTest {
    @Test public void companionCannotUseMainVaultAndPtysReleaseDescriptors() throws Exception {
        Context context=InstrumentationRegistry.getInstrumentation().getTargetContext();
        KeyStore store=KeyStore.getInstance("AndroidKeyStore");store.load(null);
        assertNull("Main vault key must not exist in the companion namespace",store.getKey("com.pocketxterm.app.connections.v1",null));
        boolean denied=false;
        try(FileInputStream input=new FileInputStream("/data/user/0/com.pocketxterm.app/no_backup/connection-vault/connections.sqlite3")){input.read();}catch(IOException expected){denied=true;}
        assertTrue("Main app database must be inaccessible",denied);
        File home=new File(context.getNoBackupFilesDir(),"pty-instrumented");home.mkdirs();
        int[] warm=NativePty.INSTANCE.open(home.getAbsolutePath(),80,24);assertNotNull(warm);NativePty.INSTANCE.terminate(warm[0],warm[1]);
        int before=new File("/proc/self/fd").list().length;
        for(int i=0;i<50;i++){
            int[] shell=NativePty.INSTANCE.open(home.getAbsolutePath(),80,24);assertNotNull(shell);
            NativePty.INSTANCE.terminate(shell[0],shell[1]);
        }
        NativePty.INSTANCE.sweep();
        int after=new File("/proc/self/fd").list().length;
        System.out.println("Companion PTY descriptors after 50 cycles: "+before+" -> "+after);
        assertTrue("PTY descriptors leaked: "+before+" -> "+after,after<=before+2);
        assertTrue(home.delete());
    }
}
