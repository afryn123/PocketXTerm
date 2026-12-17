plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}
android {
    namespace = "com.pocketxterm.local"
    compileSdk = 37
    // targetSdk 28 on purpose: Android only lets apps targeting <= 28 execute
    // files in their own data directory, which `afr` packages need (verified
    // on Android 12: untrusted_app_27 can exec, untrusted_app gets EACCES).
    // Sideload-only, like Termux. The main app keeps the current target SDK.
    defaultConfig { applicationId = "com.pocketxterm.local"; minSdk = 24; targetSdk = 28; versionCode = 1; versionName = "0.1.0"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner" }
    // build/native: the PTY library; prebuilt/jniLibs: nano, ssh, scp and
    // ssh-keygen from scripts/local-tools (packaged as lib*.so so Android
    // installs them as executable files).
    // build/afr: the afr package manager (arm64 only, see afrClient below).
    sourceSets.getByName("main").jniLibs.srcDirs("build/native", "build/afr", "prebuilt/jniLibs")
    // The tools are exec()'d, so they must be extracted to nativeLibraryDir
    // instead of staying compressed inside the APK.
    packaging { jniLibs { useLegacyPackaging = true } }
    buildTypes {
        getByName("release") {
            // Must match the main app's certificate (see app/build.gradle.kts).
            if (System.getenv("PX_BETA_DEBUG_SIGNING") == "1") {
                signingConfig = signingConfigs.getByName("debug")
            }
        }
    }
    // The old target is intentional (see defaultConfig); Play-only lint check.
    lint { disable += "ExpiredTargetSdkVersion" }
    compileOptions { sourceCompatibility = JavaVersion.VERSION_1_8; targetCompatibility = JavaVersion.VERSION_1_8 }
}
kotlin { compilerOptions { jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_1_8 } }
dependencies {
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}
val shellSdk = System.getenv("ANDROID_HOME") ?: "${System.getenv("LOCALAPPDATA")}/Android/Sdk"
val shellClang = file("$shellSdk/ndk/28.2.13676358/toolchains/llvm/prebuilt/windows-x86_64/bin/clang.exe")
val nativePty = tasks.register("nativePty") {
    val compiler = shellClang.absolutePath
    val source = file("src/main/cpp/pty.c")
    inputs.file(source)
    val output = layout.buildDirectory.dir("native")
    outputs.dir(output)
    doLast {
        for ((abi, target) in mapOf("arm64-v8a" to "aarch64-linux-android24", "armeabi-v7a" to "armv7a-linux-androideabi24", "x86_64" to "x86_64-linux-android24", "x86" to "i686-linux-android24")) {
            val folder = output.get().dir(abi).asFile.apply { mkdirs() }
            val process = ProcessBuilder(compiler, "--target=$target", "-shared", "-fPIC", "-O2", "-Wall", "-Wextra", "-Werror", "-Wl,-z,max-page-size=16384", source.absolutePath, "-o", folder.resolve("liblocalpty.so").absolutePath)
                .redirectErrorStream(true).start()
            val result = process.inputStream.bufferedReader().readText()
            check(process.waitFor() == 0) { result }
        }
    }
}
// afr (Rust, ../../../../afr/client) for arm64, the only package architecture.
// PX_AFR_DEV_KEY=1 also trusts afr/keys/dev.pub: local test builds only.
val afrClient = tasks.register("afrClient") {
    val workspace = rootProject.file("../../../afr")
    val devKey = System.getenv("PX_AFR_DEV_KEY") == "1"
    inputs.property("devKey", devKey)
    inputs.files(fileTree(workspace) { include("client/**", "format/**", "keys/**", "Cargo.toml", "Cargo.lock"); exclude("target/**") })
    val output = layout.buildDirectory.dir("afr")
    outputs.dir(output)
    val ndkBin = shellClang.parentFile.absolutePath
    doLast {
        val bin = File(ndkBin)
        val clang = bin.resolve("aarch64-linux-android24-clang.cmd").absolutePath
        val command = mutableListOf("cargo", "build", "-p", "afr", "--release", "--locked", "--target", "aarch64-linux-android")
        if (devKey) command += listOf("--features", "dev-key")
        val process = ProcessBuilder(command).directory(workspace).redirectErrorStream(true).apply {
            environment()["CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER"] = clang
            environment()["CC_aarch64_linux_android"] = clang
            environment()["AR_aarch64_linux_android"] = bin.resolve("llvm-ar.exe").absolutePath
            environment()["CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS"] = "-C link-arg=-Wl,-z,max-page-size=16384"
        }.start()
        val log = process.inputStream.bufferedReader().readText()
        check(process.waitFor() == 0) { log }
        val folder = output.get().dir("arm64-v8a").asFile.apply { mkdirs() }
        workspace.resolve("target/aarch64-linux-android/release/afr").copyTo(folder.resolve("libafr.so"), overwrite = true)
    }
}
// mksh cannot read a profile with CRLF line endings (see .gitattributes).
val shellProfile = tasks.register("shellProfile") {
    val profile = file("src/main/assets/mkshrc")
    inputs.file(profile)
    doLast { check('\r' !in profile.readText()) { "$profile has CRLF line endings; the local shell needs LF" } }
}
tasks.named("preBuild") { dependsOn(nativePty, afrClient, shellProfile) }
