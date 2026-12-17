#define _GNU_SOURCE
#include <jni.h>
#include <unistd.h>
#include <fcntl.h>
#include <stdlib.h>
#include <stdio.h>
#include <errno.h>
#include <signal.h>
#include <poll.h>
#include <sys/ioctl.h>
#include <sys/resource.h>
#include <sys/prctl.h>
#include <sys/wait.h>
#include <sys/stat.h>
#include <dirent.h>

JNIEXPORT jintArray JNICALL Java_com_pocketxterm_local_NativePty_open(JNIEnv *env, jobject self, jstring directory, jint cols, jint rows) {
    (void)self;
    const char *home = (*env)->GetStringUTFChars(env, directory, NULL);
    if (!home) return NULL;
    char home_env[4096], tmp_env[4096], rc_env[4096], path_env[4096], slave_name[128];
    int master = posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC | O_NONBLOCK);
    if (master < 0 || grantpt(master) || unlockpt(master) || ptsname_r(master, slave_name, sizeof(slave_name))) {
        if (master >= 0) close(master);
        (*env)->ReleaseStringUTFChars(env, directory, home); return NULL;
    }
    if (snprintf(home_env, sizeof(home_env), "HOME=%s", home) >= (int)sizeof(home_env) || snprintf(tmp_env, sizeof(tmp_env), "TMPDIR=%s/tmp", home) >= (int)sizeof(tmp_env)
        || snprintf(rc_env, sizeof(rc_env), "ENV=%s/.pocketxterm/mkshrc", home) >= (int)sizeof(rc_env)
        // Bundled tools (nano, ssh, scp, ssh-keygen) first; see installTools().
        || snprintf(path_env, sizeof(path_env), "PATH=%s/.pocketxterm/bin:/data/data/com.pocketxterm.local/files/usr/bin:/system/bin:/system/xbin", home) >= (int)sizeof(path_env)) {
        close(master); (*env)->ReleaseStringUTFChars(env, directory, home); return NULL;
    }
    char *argv[] = {"sh", "-i", NULL};
    // ENV: interactive mksh runs this profile (prompt, colors, aliases) instead
    // of /system/etc/mkshrc. A missing file is ignored by the shell.
    char *vars[] = {home_env, tmp_env, rc_env, path_env, "TERM=xterm-256color", "LANG=C.UTF-8", "COLORTERM=truecolor", NULL};
    struct rlimit limit;
    if (getrlimit(RLIMIT_NOFILE, &limit)) limit.rlim_cur = 65536;
    struct winsize size = {.ws_row = (unsigned short)rows, .ws_col = (unsigned short)cols};
    ioctl(master, TIOCSWINSZ, &size);
    pid_t parent = getpid();
    prctl(PR_SET_CHILD_SUBREAPER, 1);
    pid_t pid = fork();
    if (pid == 0) {
        // Only async-signal-safe operations after fork from the Android VM.
        prctl(PR_SET_PDEATHSIG, SIGKILL);
        if (getppid() != parent || setsid() < 0) _exit(126);
        int slave = open(slave_name, O_RDWR);
        if (slave < 0 || ioctl(slave, TIOCSCTTY, 0) < 0) _exit(126);
        if (dup2(slave, 0) < 0 || dup2(slave, 1) < 0 || dup2(slave, 2) < 0) _exit(126);
        for (rlim_t fd = 3; fd < limit.rlim_cur; fd++) close((int)fd);
        struct rlimit descriptors = {.rlim_cur = 256, .rlim_max = 256};
        struct rlimit processes = {.rlim_cur = 128, .rlim_max = 128};
        setrlimit(RLIMIT_NOFILE, &descriptors);
        setrlimit(RLIMIT_NPROC, &processes);
        if (chdir(home) < 0) _exit(126);
        execve("/system/bin/sh", argv, vars);
        _exit(127);
    }
    (*env)->ReleaseStringUTFChars(env, directory, home);
    if (pid < 0) { close(master); return NULL; }
    jint values[] = {pid, master};
    jintArray result = (*env)->NewIntArray(env, 2);
    if (!result) { kill(-pid, SIGKILL); close(master); waitpid(pid, NULL, 0); return NULL; }
    (*env)->SetIntArrayRegion(env, result, 0, 2, values);
    return result;
}
JNIEXPORT void JNICALL Java_com_pocketxterm_local_NativePty_sweep(JNIEnv *env, jobject self) {
    (void)env; (void)self;
    // When all sessions have closed, also stop same-UID daemons that escaped
    // their original process group. This UID belongs only to the companion.
    DIR *directory = opendir("/proc");
    if (!directory) return;
    struct dirent *entry;
    uid_t uid = getuid(); pid_t current = getpid();
    while ((entry = readdir(directory))) {
        char *end; long id = strtol(entry->d_name, &end, 10);
        if (*end || id <= 1 || id == current) continue;
        char path[96]; struct stat info;
        snprintf(path, sizeof(path), "/proc/%ld", id);
        if (!stat(path, &info) && info.st_uid == uid) kill((pid_t)id, SIGKILL);
    }
    closedir(directory);
    while (waitpid(-1, NULL, WNOHANG) > 0) {}
}
JNIEXPORT jbyteArray JNICALL Java_com_pocketxterm_local_NativePty_read(JNIEnv *env, jobject self, jint fd) {
    (void)self;
    struct pollfd p = {.fd = fd, .events = POLLIN};
    int status = poll(&p, 1, 100);
    if (status < 0 && errno != EINTR) return NULL;
    char bytes[16384];
    ssize_t length = status > 0 ? read(fd, bytes, sizeof(bytes)) : -1;
    if (status > 0 && (length == 0 || (length < 0 && errno != EINTR && errno != EAGAIN))) return NULL;
    if (length < 0) length = 0;
    jbyteArray result = (*env)->NewByteArray(env, (jsize)length);
    if (result && length) (*env)->SetByteArrayRegion(env, result, 0, (jsize)length, (jbyte *)bytes);
    return result;
}
JNIEXPORT jint JNICALL Java_com_pocketxterm_local_NativePty_write(JNIEnv *env, jobject self, jint fd, jbyteArray data) {
    (void)self;
    jsize length = (*env)->GetArrayLength(env, data);
    if (length > 65536) return -1;
    jbyte *bytes = (*env)->GetByteArrayElements(env, data, NULL);
    if (!bytes) return -1;
    // Bound a blocked input write; never block a Binder/main thread.
    ssize_t sent = write(fd, bytes, (size_t)length);
    (*env)->ReleaseByteArrayElements(env, data, bytes, JNI_ABORT);
    return (jint)sent;
}
JNIEXPORT void JNICALL Java_com_pocketxterm_local_NativePty_resize(JNIEnv *env, jobject self, jint fd, jint cols, jint rows) {
    (void)env; (void)self;
    struct winsize size = {.ws_row = (unsigned short)rows, .ws_col = (unsigned short)cols};
    ioctl(fd, TIOCSWINSZ, &size);
}
JNIEXPORT void JNICALL Java_com_pocketxterm_local_NativePty_terminate(JNIEnv *env, jobject self, jint pid, jint fd) {
    (void)env; (void)self;
    close(fd);
    if (pid <= 1) return;
    kill(-pid, SIGHUP);
    usleep(100000);
    kill(-pid, SIGKILL);
    kill(pid, SIGKILL); // Also covers cancellation before the child calls setsid.
    for (int i = 0; i < 25; i++) {
        if (waitpid(pid, NULL, WNOHANG) != 0) return;
        usleep(20000);
    }
}
