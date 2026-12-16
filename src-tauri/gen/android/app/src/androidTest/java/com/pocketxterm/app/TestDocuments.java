package com.pocketxterm.app;

import android.content.*;
import android.content.pm.ProviderInfo;
import android.database.*;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.test.mock.MockContentResolver;
import java.io.*;

/** In-process test provider, never declared or packaged in the production app. */
public final class TestDocuments extends ContentProvider {
    private static final java.util.List<ParcelFileDescriptor> pipes=new java.util.concurrent.CopyOnWriteArrayList<>();
    static void closePipes(){for(ParcelFileDescriptor pipe:pipes)try{pipe.close();}catch(IOException ignored){}pipes.clear();}
    static final String AUTHORITY="pocketxterm.test.documents";
    final File root;
    TestDocuments(File root){try{this.root=root.getCanonicalFile();}catch(IOException error){throw new IllegalArgumentException("Bad fixture root",error);}}
    static Context context(Context target, File root) {
        MockContentResolver resolver=new MockContentResolver(target);
        TestDocuments provider=new TestDocuments(root);ProviderInfo info=new ProviderInfo();info.authority=AUTHORITY;info.exported=false;provider.attachInfo(target,info);resolver.addProvider(AUTHORITY,provider);
        return new ContextWrapper(target){@Override public ContentResolver getContentResolver(){return resolver;}@Override public Context getApplicationContext(){return this;}};
    }
    static Uri uri(String name,boolean tree){return tree?DocumentsContract.buildTreeDocumentUri(AUTHORITY,name):DocumentsContract.buildDocumentUri(AUTHORITY,name);}
    private File file(Uri uri) throws IOException {
        String id=DocumentsContract.getDocumentId(uri);File result=new File(root,id).getCanonicalFile();String base=root.getCanonicalPath()+File.separator;if(!result.getPath().startsWith(base))throw new IOException("Outside fixture");return result;
    }
    @Override public boolean onCreate(){return true;}
    @Override public Cursor query(Uri uri,String[] projection,String selection,String[] args,String sort){
        MatrixCursor cursor=new MatrixCursor(projection);
        try {
            File target=file(uri);
            File[] entries=uri.getLastPathSegment().equals("children")?target.listFiles():new File[]{target};
            if(entries!=null)for(File entry:entries){Object[] values=new Object[projection.length];for(int i=0;i<projection.length;i++){
                switch(projection[i]){
                    case DocumentsContract.Document.COLUMN_DOCUMENT_ID:values[i]=root.toPath().relativize(entry.toPath()).toString().replace('\\','/');break;
                    case DocumentsContract.Document.COLUMN_DISPLAY_NAME:values[i]=entry.getName();break;
                    case DocumentsContract.Document.COLUMN_MIME_TYPE:values[i]=entry.isDirectory()?DocumentsContract.Document.MIME_TYPE_DIR:"application/octet-stream";break;
                    case DocumentsContract.Document.COLUMN_SIZE:values[i]=entry.length();break;
                }
            }cursor.addRow(values);}
        }catch(IOException error){throw new IllegalArgumentException("Bad test URI");}return cursor;
    }
    @Override public ParcelFileDescriptor openFile(Uri uri,String mode) throws FileNotFoundException {
        if("blocked.bin".equals(DocumentsContract.getDocumentId(uri)))try{ParcelFileDescriptor[] pipe=ParcelFileDescriptor.createPipe();pipes.add(pipe[1]);return pipe[0];}catch(IOException error){throw new FileNotFoundException("Pipe fixture failed");}
        if(!"r".equals(mode))throw new FileNotFoundException("Read only");try{return ParcelFileDescriptor.open(file(uri),ParcelFileDescriptor.MODE_READ_ONLY);}catch(IOException error){throw new FileNotFoundException("Fixture unavailable");}
    }
    @Override public String getType(Uri uri){return "application/octet-stream";}
    @Override public Uri insert(Uri uri,ContentValues values){throw new UnsupportedOperationException();}
    @Override public int update(Uri uri,ContentValues values,String selection,String[] args){throw new UnsupportedOperationException();}
    @Override public int delete(Uri uri,String selection,String[] args){throw new UnsupportedOperationException();}
}
