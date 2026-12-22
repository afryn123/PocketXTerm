# Add project specific ProGuard rules here.
# You can control the set of applied configuration files using the
# proguardFiles setting in build.gradle.
#
# For more details, see
#   http://developer.android.com/guide/developing/tools/proguard.html

# If your project uses WebView with JS, uncomment the following
# and specify the fully qualified class name to the JavaScript interface
# class:
#-keepclassmembers class fqcn.of.javascript.interface.for.webview {
#   public *;
#}

# Uncomment this to preserve the line number information for
# debugging stack traces.
#-keepattributes SourceFile,LineNumberTable

# If you keep the line number information, uncomment this to
# hide the original source file name.
#-renamesourcefileattribute SourceFile

# The Rust bridge loads this class by its fully qualified name.
-keep class com.pocketxterm.app.SecureStoragePlugin { *; }
-keep class com.pocketxterm.app.BackgroundPlugin { *; }
-keep class com.pocketxterm.app.FileSourcePlugin { *; }
-keep class com.pocketxterm.app.LocalShellPlugin { *; }
-keep class com.pocketxterm.app.NativeBridge { *; }
-keep class com.pocketxterm.app.CloudflarePlatformPlugin { *; }
-keep class com.pocketxterm.app.TerminalClipboardPlugin { *; }
