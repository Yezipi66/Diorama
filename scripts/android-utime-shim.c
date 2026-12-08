/*
 * 本机内核/容器层拒绝「按指定时间戳改文件时间」这件事：
 * 同一个 utimensat，传 NULL（改成当前时间）放行，传显式 timespec 就 EPERM。
 * Java 侧走的通常是 futimens(fd)，必然失败。
 *
 * 后果（都踩过）：
 *   - cargo 解包 crate 后 set mtime 失败 → `failed to set mtime`
 *   - AGP 合并资源用 `Files.copy(..., COPY_ATTRIBUTES)` → `:app:package*Resources` 挂掉
 *   - Gradle 解 aar 后给每个条目设时间戳 → `ExtractAarTransform` 挂掉
 *   - mv / cp -a 保留时间戳报「不允许的操作」
 *
 * 这个 shim 只做一件事：真实调用返回 EPERM 时咽掉错误、当作成功。
 * 其他 errno 原样返回，所以它不会掩盖真正的故障（ENOENT 之类照旧报）。
 *
 * 用法：LD_PRELOAD=/path/utime_shim.so <命令>
 * 调试：UTIME_SHIM_LOG=/path/log 会把每次被咽掉的调用记一行 —— 排查时先看这个
 * 日志确认**到底**是哪条调用被拒，别凭报错文案猜。
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

static void note(const char *what, int fd, const char *path) {
    const char *log = getenv("UTIME_SHIM_LOG");
    if (!log) return;
    FILE *f = fopen(log, "a");
    if (!f) return;
    fprintf(f, "%s fd=%d path=%s\n", what, fd, path ? path : "(null)");
    fclose(f);
}

#define WRAP_INT(sym, sig, call, patharg, fdarg)                  \
    static int (*real_##sym) sig;                                 \
    int sym sig {                                                 \
        if (!real_##sym) real_##sym = dlsym(RTLD_NEXT, #sym);     \
        if (!real_##sym) { errno = ENOSYS; return -1; }           \
        int rc = real_##sym call;                                 \
        if (rc != 0 && errno == EPERM) {                          \
            note(#sym, fdarg, patharg);                           \
            return 0;                                             \
        }                                                         \
        return rc;                                                \
    }

/* 时间戳：这是本机被拒的根源。 */
WRAP_INT(utimensat, (int fd, const char *p, const struct timespec t[2], int fl),
         (fd, p, t, fl), p, fd)
WRAP_INT(futimens, (int fd, const struct timespec t[2]), (fd, t), NULL, fd)
WRAP_INT(utimes, (const char *p, const struct timeval t[2]), (p, t), p, -1)
WRAP_INT(futimes, (int fd, const struct timeval t[2]), (fd, t), NULL, fd)
WRAP_INT(futimesat, (int fd, const char *p, const struct timeval t[2]), (fd, p, t), p, fd)

/* 权限/属主：解包器会按压缩包里的模式位去 chmod，本机同样可能被拒。
 * 这类调用失败对构建没有实质影响（文件已经对当前用户可读写），咽掉即可。 */
WRAP_INT(chmod, (const char *p, mode_t m), (p, m), p, -1)
WRAP_INT(fchmod, (int fd, mode_t m), (fd, m), NULL, fd)
WRAP_INT(fchmodat, (int fd, const char *p, mode_t m, int fl), (fd, p, m, fl), p, fd)
WRAP_INT(chown, (const char *p, uid_t u, gid_t g), (p, u, g), p, -1)
WRAP_INT(lchown, (const char *p, uid_t u, gid_t g), (p, u, g), p, -1)
WRAP_INT(fchown, (int fd, uid_t u, gid_t g), (fd, u, g), NULL, fd)
WRAP_INT(fchownat, (int fd, const char *p, uid_t u, gid_t g, int fl), (fd, p, u, g, fl), p, fd)
