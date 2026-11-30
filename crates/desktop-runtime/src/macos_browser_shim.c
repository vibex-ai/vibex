/*
 * macOS DYLD interposer for Vibex remote Agent OAuth browser handoff.
 *
 * Activated ONLY during remote-driven Agent authentication operations when
 * `VIBEX_AUTH_BROWSER_CAPTURE_DIR` is set in the process environment.
 * Local logins never inject this library and never set that variable.
 *
 * Intercepts:
 *   1. Direct `/usr/bin/open` and `/usr/bin/osascript` (`open location`)
 *      invocations via `posix_spawn`, `posix_spawnp`, `execve`, `execv`, `execvp`.
 *   2. CoreServices LaunchServices C APIs (`LSOpenCFURLRef`, `LSOpenURLsWithRole`).
 *   3. AppKit `NSWorkspace` URL-opening selectors dynamically via the Objective-C
 *      runtime (without eagerly linking AppKit).
 */

#ifdef __APPLE__

#include <CoreFoundation/CoreFoundation.h>
#include <CoreServices/CoreServices.h>
#include <ctype.h>
#include <errno.h>
#include <fcntl.h>
#include <mach-o/dyld.h>
#include <objc/message.h>
#include <objc/runtime.h>
#include <pthread.h>
#include <spawn.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <unistd.h>

#define VIBEX_CAPTURE_DIR_ENV "VIBEX_AUTH_BROWSER_CAPTURE_DIR"
#define VIBEX_MAX_URL_LEN 16384

static _Atomic uint64_t g_capture_seq = 0;

static const char *vibex_find_env_in_envp(char *const envp[], const char *key) {
    if (envp == NULL || key == NULL) {
        return NULL;
    }
    size_t key_len = strlen(key);
    for (size_t i = 0; envp[i] != NULL; i++) {
        if (strncmp(envp[i], key, key_len) == 0 && envp[i][key_len] == '=') {
            const char *val = envp[i] + key_len + 1;
            return val[0] != '\0' ? val : NULL;
        }
    }
    return NULL;
}

static const char *vibex_capture_dir(char *const envp[]) {
    const char *dir = getenv(VIBEX_CAPTURE_DIR_ENV);
    if (dir != NULL && dir[0] != '\0') {
        return dir;
    }
    return vibex_find_env_in_envp(envp, VIBEX_CAPTURE_DIR_ENV);
}

static bool vibex_has_http_scheme(const char *s) {
    if (s == NULL) {
        return false;
    }
    return strncasecmp(s, "http://", 7) == 0 || strncasecmp(s, "https://", 8) == 0;
}

static bool vibex_capture_url_to_dir(const char *dir, const char *url, size_t url_len) {
    if (dir == NULL || dir[0] == '\0' || url == NULL || url_len == 0 ||
        url_len > VIBEX_MAX_URL_LEN) {
        return false;
    }
    if (!vibex_has_http_scheme(url)) {
        return false;
    }

    pid_t pid = getpid();
    uint64_t seq = atomic_fetch_add(&g_capture_seq, 1);

    char tmp_path[4096];
    char dst_path[4096];
    int n_tmp = snprintf(
        tmp_path,
        sizeof(tmp_path),
        "%s/.dylib_%d_%llu.tmp",
        dir,
        (int)pid,
        (unsigned long long)seq
    );
    int n_dst = snprintf(
        dst_path,
        sizeof(dst_path),
        "%s/dylib_%d_%llu.url",
        dir,
        (int)pid,
        (unsigned long long)seq
    );
    if (n_tmp <= 0 || (size_t)n_tmp >= sizeof(tmp_path) || n_dst <= 0 ||
        (size_t)n_dst >= sizeof(dst_path)) {
        return false;
    }

    int fd = open(tmp_path, O_WRONLY | O_CREAT | O_EXCL, 0600);
    if (fd < 0) {
        return false;
    }

    size_t written = 0;
    bool ok = true;
    while (written < url_len) {
        ssize_t w = write(fd, url + written, url_len - written);
        if (w < 0) {
            if (errno == EINTR) {
                continue;
            }
            ok = false;
            break;
        }
        written += (size_t)w;
    }
    if (ok) {
        const char nl = '\n';
        if (write(fd, &nl, 1) != 1) {
            ok = false;
        }
    }
    close(fd);

    if (!ok || rename(tmp_path, dst_path) != 0) {
        unlink(tmp_path);
        return false;
    }
    return true;
}

static bool vibex_capture_cstr(const char *dir, const char *url) {
    if (url == NULL) {
        return false;
    }
    return vibex_capture_url_to_dir(dir, url, strlen(url));
}

static const char *vibex_basename(const char *path) {
    if (path == NULL) {
        return "";
    }
    const char *slash = strrchr(path, '/');
    return slash != NULL ? slash + 1 : path;
}

static const char *vibex_extract_url_from_open_argv(char *const argv[]) {
    if (argv == NULL) {
        return NULL;
    }
    for (size_t i = 1; argv[i] != NULL; i++) {
        const char *arg = argv[i];
        if (vibex_has_http_scheme(arg)) {
            return arg;
        }
        if (strncasecmp(arg, "--url=", 6) == 0 && vibex_has_http_scheme(arg + 6)) {
            return arg + 6;
        }
        if (strncasecmp(arg, "url=", 4) == 0 && vibex_has_http_scheme(arg + 4)) {
            return arg + 4;
        }
    }
    return NULL;
}

static bool vibex_contains_case_insensitive(const char *haystack, const char *needle) {
    if (haystack == NULL || needle == NULL || needle[0] == '\0') {
        return false;
    }
    size_t needle_len = strlen(needle);
    for (const char *p = haystack; *p != '\0'; p++) {
        if (strncasecmp(p, needle, needle_len) == 0) {
            return true;
        }
    }
    return false;
}

static bool vibex_extract_url_from_osascript_argv(
    char *const argv[],
    const char **out_start,
    size_t *out_len
) {
    if (argv == NULL) {
        return false;
    }
    bool saw_open_location = false;
    const char *found_start = NULL;
    size_t found_len = 0;

    for (size_t i = 1; argv[i] != NULL; i++) {
        const char *arg = argv[i];
        if (vibex_contains_case_insensitive(arg, "open location")) {
            saw_open_location = true;
        }
        if (found_start == NULL) {
            for (const char *p = arg; *p != '\0'; p++) {
                if (vibex_has_http_scheme(p)) {
                    const char *end = p;
                    while (*end != '\0' && !isspace((unsigned char)*end) && *end != '"' &&
                           *end != '\'' && *end != ')' && *end != '>' && *end != '\\') {
                        end++;
                    }
                    if (end > p) {
                        found_start = p;
                        found_len = (size_t)(end - p);
                        break;
                    }
                }
            }
        }
    }

    if (saw_open_location && found_start != NULL && found_len > 0) {
        *out_start = found_start;
        *out_len = found_len;
        return true;
    }
    return false;
}

static bool vibex_try_intercept_command(
    const char *path,
    char *const argv[],
    char *const envp[]
) {
    const char *dir = vibex_capture_dir(envp);
    if (dir == NULL || path == NULL || argv == NULL) {
        return false;
    }
    const char *base = vibex_basename(path);
    if (strcmp(base, "open") == 0) {
        const char *url = vibex_extract_url_from_open_argv(argv);
        if (url != NULL) {
            return vibex_capture_cstr(dir, url);
        }
        return false;
    }
    if (strcmp(base, "osascript") == 0) {
        const char *start = NULL;
        size_t len = 0;
        if (vibex_extract_url_from_osascript_argv(argv, &start, &len)) {
            return vibex_capture_url_to_dir(dir, start, len);
        }
        return false;
    }
    return false;
}

/* ---------- 1. Process launch interposition (posix_spawn / exec*) ---------- */

static int vibex_posix_spawn(
    pid_t *restrict pid,
    const char *restrict path,
    const posix_spawn_file_actions_t *file_actions,
    const posix_spawnattr_t *restrict attrp,
    char *const argv[restrict],
    char *const envp[restrict]
) {
    if (vibex_try_intercept_command(path, argv, envp)) {
        char *true_argv[] = { (char *)"true", NULL };
        return posix_spawn(pid, "/usr/bin/true", file_actions, attrp, true_argv, envp);
    }
    return posix_spawn(pid, path, file_actions, attrp, argv, envp);
}

static int vibex_posix_spawnp(
    pid_t *restrict pid,
    const char *restrict file,
    const posix_spawn_file_actions_t *file_actions,
    const posix_spawnattr_t *restrict attrp,
    char *const argv[restrict],
    char *const envp[restrict]
) {
    if (vibex_try_intercept_command(file, argv, envp)) {
        char *true_argv[] = { (char *)"true", NULL };
        return posix_spawn(pid, "/usr/bin/true", file_actions, attrp, true_argv, envp);
    }
    return posix_spawnp(pid, file, file_actions, attrp, argv, envp);
}

static int vibex_execve(const char *path, char *const argv[], char *const envp[]) {
    if (vibex_try_intercept_command(path, argv, envp)) {
        _exit(0);
    }
    return execve(path, argv, envp);
}

static int vibex_execv(const char *path, char *const argv[]) {
    if (vibex_try_intercept_command(path, argv, NULL)) {
        _exit(0);
    }
    return execv(path, argv);
}

static int vibex_execvp(const char *file, char *const argv[]) {
    if (vibex_try_intercept_command(file, argv, NULL)) {
        _exit(0);
    }
    return execvp(file, argv);
}

/* ---------- 2. CoreServices LaunchServices C API interposition ---------- */

static bool vibex_capture_cfurl(CFURLRef cf_url) {
    const char *dir = vibex_capture_dir(NULL);
    if (dir == NULL || cf_url == NULL) {
        return false;
    }
    CFStringRef str = CFURLGetString(cf_url);
    if (str == NULL) {
        return false;
    }
    char buf[VIBEX_MAX_URL_LEN + 1];
    if (!CFStringGetCString(str, buf, (CFIndex)sizeof(buf), kCFStringEncodingUTF8)) {
        return false;
    }
    return vibex_capture_cstr(dir, buf);
}

static OSStatus vibex_LSOpenCFURLRef(CFURLRef inURL, CFURLRef *outLaunchedURL) {
    if (vibex_capture_cfurl(inURL)) {
        if (outLaunchedURL != NULL) {
            *outLaunchedURL = NULL;
        }
        return noErr;
    }
    return LSOpenCFURLRef(inURL, outLaunchedURL);
}

static OSStatus vibex_LSOpenURLsWithRole(
    CFArrayRef inURLs,
    LSRolesMask inRole,
    const AEKeyDesc *inAEParam,
    const LSApplicationParameters *inAppParams,
    ProcessSerialNumber *outPSNs,
    CFIndex inMaxPSNCount
) {
    const char *dir = vibex_capture_dir(NULL);
    if (dir != NULL && inURLs != NULL) {
        CFIndex count = CFArrayGetCount(inURLs);
        bool captured_any = false;
        for (CFIndex i = 0; i < count; i++) {
            CFTypeRef item = CFArrayGetValueAtIndex(inURLs, i);
            if (item != NULL && CFGetTypeID(item) == CFURLGetTypeID()) {
                if (vibex_capture_cfurl((CFURLRef)item)) {
                    captured_any = true;
                }
            }
        }
        if (captured_any) {
            if (outPSNs != NULL && inMaxPSNCount > 0) {
                memset(outPSNs, 0, (size_t)inMaxPSNCount * sizeof(ProcessSerialNumber));
            }
            return noErr;
        }
    }
    return LSOpenURLsWithRole(inURLs, inRole, inAEParam, inAppParams, outPSNs, inMaxPSNCount);
}

typedef struct {
    const void *replacement;
    const void *original;
} vibex_interpose_t;

#define VIBEX_INTERPOSE(repl, orig)                                               \
    __attribute__((used, section("__DATA,__interpose")))                          \
    static vibex_interpose_t vibex_interpose_##orig = {                           \
        (const void *)(unsigned long)&(repl),                                     \
        (const void *)(unsigned long)&(orig)                                      \
    }

VIBEX_INTERPOSE(vibex_posix_spawn, posix_spawn);
VIBEX_INTERPOSE(vibex_posix_spawnp, posix_spawnp);
VIBEX_INTERPOSE(vibex_execve, execve);
VIBEX_INTERPOSE(vibex_execv, execv);
VIBEX_INTERPOSE(vibex_execvp, execvp);
VIBEX_INTERPOSE(vibex_LSOpenCFURLRef, LSOpenCFURLRef);
VIBEX_INTERPOSE(vibex_LSOpenURLsWithRole, LSOpenURLsWithRole);

/* ---------- 3. Dynamic Objective-C NSWorkspace swizzling ---------- */

struct vibex_objc_block {
    void *isa;
    int flags;
    int reserved;
    void (*invoke)(void *, id, id);
};

static pthread_mutex_t g_swizzle_mutex = PTHREAD_MUTEX_INITIALIZER;
static IMP g_orig_open_url = NULL;
static IMP g_orig_open_url_opts = NULL;
static IMP g_orig_open_urls_app_opts = NULL;
static IMP g_orig_open_url_config = NULL;
static IMP g_orig_open_urls_app_config = NULL;

static bool vibex_capture_nsurl(id nsurl) {
    const char *dir = vibex_capture_dir(NULL);
    if (dir == NULL || nsurl == NULL) {
        return false;
    }
    SEL abs_sel = sel_registerName("absoluteString");
    SEL utf8_sel = sel_registerName("UTF8String");
    id nsstr = ((id (*)(id, SEL))objc_msgSend)(nsurl, abs_sel);
    if (nsstr == NULL) {
        return false;
    }
    const char *cstr = ((const char *(*)(id, SEL))objc_msgSend)(nsstr, utf8_sel);
    return vibex_capture_cstr(dir, cstr);
}

static bool vibex_capture_nsurl_array(id nsurls) {
    const char *dir = vibex_capture_dir(NULL);
    if (dir == NULL || nsurls == NULL) {
        return false;
    }
    SEL count_sel = sel_registerName("count");
    SEL obj_at_sel = sel_registerName("objectAtIndex:");
    unsigned long count = ((unsigned long (*)(id, SEL))objc_msgSend)(nsurls, count_sel);
    bool captured_any = false;
    for (unsigned long i = 0; i < count; i++) {
        id item = ((id (*)(id, SEL, unsigned long))objc_msgSend)(nsurls, obj_at_sel, i);
        if (vibex_capture_nsurl(item)) {
            captured_any = true;
        }
    }
    return captured_any;
}

static id vibex_current_running_app(void) {
    Class cls = objc_getClass("NSRunningApplication");
    if (cls == NULL) {
        return NULL;
    }
    SEL cur_sel = sel_registerName("currentApplication");
    return ((id (*)(id, SEL))objc_msgSend)((id)cls, cur_sel);
}

static BOOL vibex_nsworkspace_open_url(id self, SEL _cmd, id url) {
    if (vibex_capture_nsurl(url)) {
        return 1;
    }
    if (g_orig_open_url != NULL) {
        return ((BOOL (*)(id, SEL, id))g_orig_open_url)(self, _cmd, url);
    }
    return 0;
}

static id vibex_nsworkspace_open_url_opts(
    id self,
    SEL _cmd,
    id url,
    unsigned long options,
    id config,
    id *error
) {
    if (vibex_capture_nsurl(url)) {
        if (error != NULL) {
            *error = NULL;
        }
        return vibex_current_running_app();
    }
    if (g_orig_open_url_opts != NULL) {
        return ((id (*)(id, SEL, id, unsigned long, id, id *))g_orig_open_url_opts)(
            self, _cmd, url, options, config, error
        );
    }
    return NULL;
}

static id vibex_nsworkspace_open_urls_app_opts(
    id self,
    SEL _cmd,
    id urls,
    id app_url,
    unsigned long options,
    id config,
    id *error
) {
    if (vibex_capture_nsurl_array(urls)) {
        if (error != NULL) {
            *error = NULL;
        }
        return vibex_current_running_app();
    }
    if (g_orig_open_urls_app_opts != NULL) {
        return ((id (*)(id, SEL, id, id, unsigned long, id, id *))g_orig_open_urls_app_opts)(
            self, _cmd, urls, app_url, options, config, error
        );
    }
    return NULL;
}

static void vibex_nsworkspace_open_url_config(
    id self,
    SEL _cmd,
    id url,
    id config,
    void *completion_handler
) {
    if (vibex_capture_nsurl(url)) {
        if (completion_handler != NULL) {
            struct vibex_objc_block *blk = (struct vibex_objc_block *)completion_handler;
            if (blk->invoke != NULL) {
                blk->invoke(completion_handler, vibex_current_running_app(), NULL);
            }
        }
        return;
    }
    if (g_orig_open_url_config != NULL) {
        ((void (*)(id, SEL, id, id, void *))g_orig_open_url_config)(
            self, _cmd, url, config, completion_handler
        );
    }
}

static void vibex_nsworkspace_open_urls_app_config(
    id self,
    SEL _cmd,
    id urls,
    id app_url,
    id config,
    void *completion_handler
) {
    if (vibex_capture_nsurl_array(urls)) {
        if (completion_handler != NULL) {
            struct vibex_objc_block *blk = (struct vibex_objc_block *)completion_handler;
            if (blk->invoke != NULL) {
                blk->invoke(completion_handler, vibex_current_running_app(), NULL);
            }
        }
        return;
    }
    if (g_orig_open_urls_app_config != NULL) {
        ((void (*)(id, SEL, id, id, id, void *))g_orig_open_urls_app_config)(
            self, _cmd, urls, app_url, config, completion_handler
        );
    }
}

static void vibex_swizzle_one(Class cls, const char *sel_name, IMP replacement, IMP *orig_slot) {
    Method m = class_getInstanceMethod(cls, sel_registerName(sel_name));
    if (m == NULL) {
        return;
    }
    IMP current = method_getImplementation(m);
    if (current == replacement) {
        return;
    }
    *orig_slot = current;
    method_setImplementation(m, replacement);
}

static void vibex_try_swizzle_nsworkspace(void) {
    if (vibex_capture_dir(NULL) == NULL) {
        return;
    }
    Class cls = objc_getClass("NSWorkspace");
    if (cls == NULL) {
        return;
    }
    pthread_mutex_lock(&g_swizzle_mutex);
    vibex_swizzle_one(cls, "openURL:", (IMP)vibex_nsworkspace_open_url, &g_orig_open_url);
    vibex_swizzle_one(
        cls,
        "openURL:options:configuration:error:",
        (IMP)vibex_nsworkspace_open_url_opts,
        &g_orig_open_url_opts
    );
    vibex_swizzle_one(
        cls,
        "openURLs:withApplicationAtURL:options:configuration:error:",
        (IMP)vibex_nsworkspace_open_urls_app_opts,
        &g_orig_open_urls_app_opts
    );
    vibex_swizzle_one(
        cls,
        "openURL:configuration:completionHandler:",
        (IMP)vibex_nsworkspace_open_url_config,
        &g_orig_open_url_config
    );
    vibex_swizzle_one(
        cls,
        "openURLs:withApplicationAtURL:configuration:completionHandler:",
        (IMP)vibex_nsworkspace_open_urls_app_config,
        &g_orig_open_urls_app_config
    );
    pthread_mutex_unlock(&g_swizzle_mutex);
}

static void vibex_on_image_added(const struct mach_header *mh, intptr_t vmaddr_slide) {
    (void)mh;
    (void)vmaddr_slide;
    vibex_try_swizzle_nsworkspace();
}

__attribute__((constructor)) static void vibex_shim_init(void) {
    if (vibex_capture_dir(NULL) == NULL) {
        return;
    }
    vibex_try_swizzle_nsworkspace();
    _dyld_register_func_for_add_image(vibex_on_image_added);
}

#endif /* __APPLE__ */
