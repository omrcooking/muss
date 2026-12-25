use crate::types::Type;

pub const MUSS_RUNTIME_HEADER: &str = r#"#define _CRT_SECURE_NO_WARNINGS
#ifndef _WIN32
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#ifdef __APPLE__
#ifndef _DARWIN_C_SOURCE
#define _DARWIN_C_SOURCE 1
#endif
#endif
#endif

#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <stdbool.h>
#include <string.h>
#include <ctype.h>
#include <math.h>
#include <time.h>
#include <setjmp.h>
#include <errno.h>
#include <fcntl.h>
#include <sys/stat.h>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <direct.h>
#include <process.h>
#include <io.h>
#else
#include <unistd.h>
#include <dirent.h>
#include <sys/wait.h>
#endif

#ifdef _OPENMP
#include <omp.h>
#endif

#if defined(MUSS_OVERBOOST)
#if defined(__clang__)
#define MUSS_SIMD_HINT _Pragma("clang loop vectorize(enable)")
#elif defined(__GNUC__)
#define MUSS_SIMD_HINT _Pragma("GCC ivdep")
#else
#define MUSS_SIMD_HINT
#endif
#define MUSS_INLINE static inline __attribute__((always_inline))
#define MUSS_HOT __attribute__((hot))
#define MUSS_BOUNDS_CHECK(idx, len) ((void)0)
#else
#define MUSS_SIMD_HINT
#define MUSS_INLINE static inline
#define MUSS_HOT
#define MUSS_BOUNDS_CHECK(idx, len) \
    do { if ((idx) < 0 || (idx) >= (len)) { fprintf(stderr, "Muss panic: index %lld out of bounds (len=%lld)\n", (long long)(idx), (long long)(len)); exit(1); } } while(0)
#endif

/* ============ Fast Thread-Local Arena (OVERBOOST) ============ */
#ifdef MUSS_OVERBOOST
#define MUSS_ARENA_CHUNK (1024 * 1024)
typedef struct {
    char* ptr;
    size_t used;
    size_t cap;
} MussArena;
static _Thread_local MussArena muss_tl_arena = { NULL, 0, 0 };
static inline void* muss_str_alloc(size_t n) {
    if (n > 65536) return malloc(n);
    size_t aligned = (n + 7u) & ~7u;
    if (muss_tl_arena.used + aligned > muss_tl_arena.cap) {
        size_t cap = MUSS_ARENA_CHUNK;
        muss_tl_arena.ptr = (char*)malloc(cap);
        muss_tl_arena.used = 0;
        muss_tl_arena.cap = muss_tl_arena.ptr ? cap : 0;
        if (!muss_tl_arena.ptr) return malloc(n);
    }
    void* out = muss_tl_arena.ptr + muss_tl_arena.used;
    muss_tl_arena.used += aligned;
    return out;
}
#else
static inline void* muss_str_alloc(size_t n) { return malloc(n); }
#endif

/* ============ MussStr ============ */
typedef struct {
    const char* data;
    int64_t len;
} MussStr;

static inline MussStr muss_str_lit(const char* s, int64_t len) {
    MussStr r; r.data = s; r.len = len; return r;
}

static inline MussStr muss_str_cstr(const char* s) {
    if (!s) return muss_str_lit("", 0);
    int64_t n = (int64_t)strlen(s);
    char* buf = (char*)muss_str_alloc((size_t)n + 1);
    memcpy(buf, s, (size_t)n + 1);
    return muss_str_lit(buf, n);
}

static inline MussStr muss_str_copy_len(const char* s, int64_t n) {
    if (n <= 0) return muss_str_lit("", 0);
    char* buf = (char*)muss_str_alloc((size_t)n + 1);
    memcpy(buf, s, (size_t)n);
    buf[n] = '\0';
    return muss_str_lit(buf, n);
}

static inline int64_t muss_str_len(MussStr s) { return s.len; }

static inline bool muss_str_eq(MussStr a, MussStr b) {
    return a.len == b.len && (a.len == 0 || memcmp(a.data, b.data, (size_t)a.len) == 0);
}

static inline int muss_str_cmp(MussStr a, MussStr b) {
    int64_t minl = a.len < b.len ? a.len : b.len;
    int c = minl > 0 ? memcmp(a.data, b.data, (size_t)minl) : 0;
    if (c != 0) return c;
    return (a.len < b.len) ? -1 : ((a.len > b.len) ? 1 : 0);
}

static inline MussStr muss_str_concat(MussStr a, MussStr b) {
    int64_t n = a.len + b.len;
    char* buf = (char*)muss_str_alloc((size_t)n + 1);
    if (a.len > 0) memcpy(buf, a.data, (size_t)a.len);
    if (b.len > 0) memcpy(buf + a.len, b.data, (size_t)b.len);
    buf[n] = '\0';
    return muss_str_lit(buf, n);
}

static inline MussStr muss_str_repeat(MussStr a, int64_t times) {
    if (times <= 0 || a.len == 0) return muss_str_lit("", 0);
    int64_t n = a.len * times;
    char* buf = (char*)muss_str_alloc((size_t)n + 1);
    for (int64_t i = 0; i < times; i++) {
        memcpy(buf + i * a.len, a.data, (size_t)a.len);
    }
    buf[n] = '\0';
    return muss_str_lit(buf, n);
}

static inline MussStr muss_str_index(MussStr s, int64_t idx) {
    if (idx < 0) idx += s.len;
    MUSS_BOUNDS_CHECK(idx, s.len);
    return muss_str_copy_len(s.data + idx, 1);
}

static inline MussStr muss_str_slice(MussStr s, int64_t start, int64_t end) {
    if (start < 0) start += s.len;
    if (end < 0) end += s.len;
    if (start < 0) start = 0;
    if (end > s.len) end = s.len;
    if (end <= start) return muss_str_lit("", 0);
    return muss_str_copy_len(s.data + start, end - start);
}

static inline MussStr muss_str_upper(MussStr s) {
    char* buf = (char*)muss_str_alloc((size_t)s.len + 1);
    for (int64_t i = 0; i < s.len; i++) buf[i] = (char)toupper((unsigned char)s.data[i]);
    buf[s.len] = '\0';
    return muss_str_lit(buf, s.len);
}

static inline MussStr muss_str_lower(MussStr s) {
    char* buf = (char*)muss_str_alloc((size_t)s.len + 1);
    for (int64_t i = 0; i < s.len; i++) buf[i] = (char)tolower((unsigned char)s.data[i]);
    buf[s.len] = '\0';
    return muss_str_lit(buf, s.len);
}

static inline MussStr muss_str_trim(MussStr s) {
    int64_t a = 0, b = s.len;
    while (a < b && isspace((unsigned char)s.data[a])) a++;
    while (b > a && isspace((unsigned char)s.data[b - 1])) b--;
    return muss_str_copy_len(s.data + a, b - a);
}

static inline MussStr muss_str_reverse(MussStr s) {
    char* buf = (char*)malloc((size_t)s.len + 1);
    for (int64_t i = 0; i < s.len; i++) buf[i] = s.data[s.len - 1 - i];
    buf[s.len] = '\0';
    return muss_str_lit(buf, s.len);
}

static inline bool muss_str_contains(MussStr s, MussStr sub) {
    if (sub.len == 0) return true;
    return strstr(s.data, sub.data) != NULL;
}

static inline bool muss_str_starts_with(MussStr s, MussStr prefix) {
    return prefix.len <= s.len && memcmp(s.data, prefix.data, (size_t)prefix.len) == 0;
}

static inline bool muss_str_ends_with(MussStr s, MussStr suffix) {
    return suffix.len <= s.len && memcmp(s.data + s.len - suffix.len, suffix.data, (size_t)suffix.len) == 0;
}

static inline int64_t muss_str_index_of(MussStr s, MussStr sub) {
    const char* p = strstr(s.data, sub.data);
    return p ? (int64_t)(p - s.data) : -1;
}

static inline MussStr muss_str_replace(MussStr s, MussStr from, MussStr to) {
    if (from.len == 0) return s;
    int64_t cap = s.len + 32, len = 0;
    char* buf = (char*)malloc((size_t)cap);
    const char* cur = s.data;
    const char* end = s.data + s.len;
    while (cur < end) {
        const char* p = strstr(cur, from.data);
        if (!p || p >= end) {
            int64_t rem = (int64_t)(end - cur);
            while (len + rem + 1 > cap) { cap *= 2; buf = (char*)realloc(buf, (size_t)cap); }
            memcpy(buf + len, cur, (size_t)rem); len += rem; break;
        }
        int64_t pre = (int64_t)(p - cur);
        while (len + pre + to.len + 1 > cap) { cap *= 2; buf = (char*)realloc(buf, (size_t)cap); }
        if (pre > 0) memcpy(buf + len, cur, (size_t)pre);
        len += pre;
        if (to.len > 0) memcpy(buf + len, to.data, (size_t)to.len);
        len += to.len;
        cur = p + from.len;
    }
    buf[len] = '\0';
    return muss_str_lit(buf, len);
}

/* ============ Format / Cast Helpers ============ */
static inline MussStr muss_i64_to_str(int64_t v) {
    char buf[64];
    int n = snprintf(buf, sizeof(buf), "%lld", (long long)v);
    return muss_str_copy_len(buf, n);
}

static inline MussStr muss_f64_to_str(double v) {
    char buf[64];
    int n = snprintf(buf, sizeof(buf), "%.6g", v);
    return muss_str_copy_len(buf, n);
}

static inline MussStr muss_bool_to_str(bool v) {
    return v ? muss_str_lit("true", 4) : muss_str_lit("false", 5);
}

static inline int64_t muss_str_to_i64(MussStr s) { return strtoll(s.data, NULL, 10); }
static inline double muss_str_to_f64(MussStr s) { return strtod(s.data, NULL); }

/* ============ Arithmetic Helpers ============ */
MUSS_INLINE int64_t muss_ipow(int64_t base, int64_t exp) {
    if (exp < 0) return 0;
    int64_t res = 1;
    while (exp > 0) {
        if (exp & 1) res *= base;
        base *= base;
        exp >>= 1;
    }
    return res;
}

MUSS_INLINE int64_t muss_floordiv(int64_t a, int64_t b) {
    int64_t q = a / b;
    int64_t r = a % b;
    if ((r != 0) && ((r < 0) != (b < 0))) q--;
    return q;
}

MUSS_INLINE int64_t muss_imod(int64_t a, int64_t b) {
    int64_t r = a % b;
    if ((r != 0) && ((r < 0) != (b < 0))) r += b;
    return r;
}

/* ============ Hash Helpers ============ */
static inline uint64_t muss_hash_i64(int64_t k) {
    uint64_t x = (uint64_t)k;
    x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9ULL;
    x = (x ^ (x >> 27)) * 0x94d049bb133111ebULL;
    return x ^ (x >> 31);
}
static inline uint64_t muss_hash_f64(double k) {
    uint64_t bits = 0; memcpy(&bits, &k, sizeof(bits));
    return muss_hash_i64((int64_t)bits);
}
static inline uint64_t muss_hash_bool(bool k) { return k ? 1231ULL : 1237ULL; }
static inline uint64_t muss_hash_str(MussStr s) {
    uint64_t h = 14695981039346656037ULL;
    for (int64_t i = 0; i < s.len; i++) {
        h ^= (unsigned char)s.data[i];
        h *= 1099511628211ULL;
    }
    return h;
}

/* ============ Math Helpers ============ */
static inline double muss_math_clamp(double x, double lo, double hi) {
    return x < lo ? lo : (x > hi ? hi : x);
}
static inline double muss_math_lerp(double a, double b, double t) {
    return a + (b - a) * t;
}
static inline double muss_math_degrees(double r) { return r * (180.0 / 3.14159265358979323846); }
static inline double muss_math_radians(double d) { return d * (3.14159265358979323846 / 180.0); }
static inline double muss_math_sign(double x) { return (x > 0.0) - (x < 0.0); }
static inline bool muss_math_is_nan(double x) { return isnan(x) != 0; }
static inline bool muss_math_is_inf(double x) { return isinf(x) != 0; }

/* ============ Builtins: chr/ord/hex/bin ============ */
static inline MussStr muss_chr(int64_t code) {
    char c = (char)(code & 0xFF);
    return muss_str_copy_len(&c, 1);
}
static inline int64_t muss_ord(MussStr s) {
    return s.len > 0 ? (int64_t)(unsigned char)s.data[0] : 0;
}
static inline MussStr muss_hex(int64_t n) {
    char buf[64];
    int len = n < 0
        ? snprintf(buf, sizeof(buf), "-0x%llx", (unsigned long long)(-n))
        : snprintf(buf, sizeof(buf), "0x%llx", (unsigned long long)n);
    return muss_str_copy_len(buf, len);
}
static inline MussStr muss_bin(int64_t n) {
    char buf[80];
    int pos = 0;
    if (n < 0) { buf[pos++] = '-'; n = -n; }
    buf[pos++] = '0'; buf[pos++] = 'b';
    if (n == 0) { buf[pos++] = '0'; }
    else {
        char rev[68]; int r = 0;
        uint64_t u = (uint64_t)n;
        while (u > 0) { rev[r++] = (u & 1) ? '1' : '0'; u >>= 1; }
        while (r > 0) buf[pos++] = rev[--r];
    }
    buf[pos] = '\0';
    return muss_str_copy_len(buf, pos);
}

/* ============ Exception Stack (try/except/finally/raise) ============ */
#define MUSS_MAX_TRY_DEPTH 64
typedef struct {
    jmp_buf frames[MUSS_MAX_TRY_DEPTH];
    int depth;
    MussStr msg;
} MussExcState;
static _Thread_local MussExcState muss_exc = { {0}, 0, { "", 0 } };
static inline void muss_raise(MussStr msg) {
    if (muss_exc.depth > 0) {
        muss_exc.msg = msg;
        longjmp(muss_exc.frames[muss_exc.depth - 1], 1);
    }
    fprintf(stderr, "Muss unhandled exception: %.*s\n", (int)msg.len, msg.data);
    exit(1);
}
static inline int64_t muss_math_gcd(int64_t a, int64_t b) {
    if (a < 0) a = -a;
    if (b < 0) b = -b;
    while (b != 0) { int64_t t = a % b; a = b; b = t; }
    return a;
}
static inline int64_t muss_math_lcm(int64_t a, int64_t b) {
    if (a == 0 || b == 0) return 0;
    return (a / muss_math_gcd(a, b)) * b;
}
static inline bool muss_math_is_prime(int64_t n) {
    if (n < 2) return false;
    if (n == 2 || n == 3) return true;
    if (n % 2 == 0 || n % 3 == 0) return false;
    for (int64_t i = 5; i * i <= n; i += 6) {
        if (n % i == 0 || n % (i + 2) == 0) return false;
    }
    return true;
}

/* ============ IO / FS / Time / Sys / Rand ============ */
#ifdef MUSS_SHARDED
extern int muss_g_argc;
extern char** muss_g_argv;
extern uint64_t muss_rng_state;
#else
static int muss_g_argc = 0;
static char** muss_g_argv = NULL;
static uint64_t muss_rng_state = 0x9E3779B97F4A7C15ULL;
#endif

static inline MussStr muss_io_read_line(void) {
    int64_t cap = 128, len = 0;
    char* buf = (char*)malloc((size_t)cap);
    int ch;
    while ((ch = fgetc(stdin)) != EOF && ch != '\n') {
        if (ch == '\r') continue;
        if (len + 2 > cap) { cap *= 2; buf = (char*)realloc(buf, (size_t)cap); }
        buf[len++] = (char)ch;
    }
    buf[len] = '\0';
    return muss_str_lit(buf, len);
}
static inline void muss_io_write(MussStr s) { fwrite(s.data, 1, (size_t)s.len, stdout); }
static inline void muss_io_writeln(MussStr s) { fwrite(s.data, 1, (size_t)s.len, stdout); fputc('\n', stdout); }
static inline void muss_io_eprintln(MussStr s) { fwrite(s.data, 1, (size_t)s.len, stderr); fputc('\n', stderr); }
static inline void muss_io_flush(void) { fflush(stdout); }

static inline MussStr muss_fs_read_file(MussStr path) {
    FILE* f = fopen(path.data, "rb");
    if (!f) return muss_str_lit("", 0);
    fseek(f, 0, SEEK_END);
    long sz = ftell(f);
    fseek(f, 0, SEEK_SET);
    if (sz < 0) { fclose(f); return muss_str_lit("", 0); }
    char* buf = (char*)malloc((size_t)sz + 1);
    size_t rd = fread(buf, 1, (size_t)sz, f);
    fclose(f);
    buf[rd] = '\0';
    return muss_str_lit(buf, (int64_t)rd);
}
static inline bool muss_fs_write_file(MussStr path, MussStr content) {
    FILE* f = fopen(path.data, "wb");
    if (!f) return false;
    fwrite(content.data, 1, (size_t)content.len, f);
    fclose(f);
    return true;
}
static inline bool muss_fs_append_file(MussStr path, MussStr content) {
    FILE* f = fopen(path.data, "ab");
    if (!f) return false;
    fwrite(content.data, 1, (size_t)content.len, f);
    fclose(f);
    return true;
}
static inline bool muss_fs_exists(MussStr path) {
    struct stat st;
    return stat(path.data, &st) == 0;
}
static inline bool muss_fs_is_file(MussStr path) {
    struct stat st;
    if (stat(path.data, &st) != 0) return false;
    return (st.st_mode & S_IFREG) != 0;
}
static inline bool muss_fs_remove_file(MussStr path) {
    return remove(path.data) == 0;
}
static inline bool muss_fs_rmdir(MussStr path) {
#ifdef _WIN32
    return _rmdir(path.data) == 0;
#else
    return rmdir(path.data) == 0;
#endif
}
static inline bool muss_fs_rename(MussStr src, MussStr dst) {
    return rename(src.data, dst.data) == 0;
}
static inline bool muss_fs_mkdir(MussStr path) {
#ifdef _WIN32
    return _mkdir(path.data) == 0;
#else
    return mkdir(path.data, 0755) == 0;
#endif
}
static inline bool muss_fs_mkdir_all(MussStr path) {
    if (path.len == 0) return false;
    char* buf = (char*)malloc((size_t)path.len + 1);
    memcpy(buf, path.data, (size_t)path.len);
    buf[path.len] = '\0';
    for (int64_t i = 1; i < path.len; i++) {
        if (buf[i] == '/' || buf[i] == '\\') {
            if (i == 2 && buf[1] == ':') continue;
            char saved = buf[i];
            buf[i] = '\0';
#ifdef _WIN32
            _mkdir(buf);
#else
            mkdir(buf, 0755);
#endif
            buf[i] = saved;
        }
    }
#ifdef _WIN32
    int rc = _mkdir(buf);
#else
    int rc = mkdir(buf, 0755);
#endif
    free(buf);
    return rc == 0 || muss_fs_exists(path);
}
static inline bool muss_fs_is_dir(MussStr path) {
    struct stat st;
    if (stat(path.data, &st) != 0) return false;
    return (st.st_mode & S_IFDIR) != 0;
}
static inline int64_t muss_fs_file_size(MussStr path) {
    struct stat st;
    if (stat(path.data, &st) != 0) return -1;
    return (int64_t)st.st_size;
}
static inline bool muss_fs_copy_file(MussStr src, MussStr dst) {
    MussStr data = muss_fs_read_file(src);
    if (!muss_fs_exists(src)) return false;
    return muss_fs_write_file(dst, data);
}

/* ============ path module ============ */
static inline MussStr muss_path_join(MussStr a, MussStr b) {
    if (a.len == 0) return b;
    if (b.len == 0) return a;
    char last = a.data[a.len - 1];
    if (last == '/' || last == '\\') return muss_str_concat(a, b);
#ifdef _WIN32
    return muss_str_concat(muss_str_concat(a, muss_str_lit("\\", 1)), b);
#else
    return muss_str_concat(muss_str_concat(a, muss_str_lit("/", 1)), b);
#endif
}
static inline MussStr muss_path_basename(MussStr p) {
    int64_t i = p.len;
    while (i > 0 && p.data[i - 1] != '/' && p.data[i - 1] != '\\') i--;
    return muss_str_copy_len(p.data + i, p.len - i);
}
static inline MussStr muss_path_dirname(MussStr p) {
    int64_t i = p.len;
    while (i > 0 && p.data[i - 1] != '/' && p.data[i - 1] != '\\') i--;
    if (i == 0) return muss_str_lit(".", 1);
    while (i > 1 && (p.data[i - 1] == '/' || p.data[i - 1] == '\\')) i--;
    return muss_str_copy_len(p.data, i);
}
static inline MussStr muss_path_ext(MussStr p) {
    MussStr base = muss_path_basename(p);
    for (int64_t i = base.len - 1; i > 0; i--) {
        if (base.data[i] == '.') return muss_str_copy_len(base.data + i, base.len - i);
    }
    return muss_str_lit("", 0);
}
static inline MussStr muss_path_stem(MussStr p) {
    MussStr base = muss_path_basename(p);
    for (int64_t i = base.len - 1; i > 0; i--) {
        if (base.data[i] == '.') return muss_str_copy_len(base.data, i);
    }
    return base;
}
static inline bool muss_path_is_abs(MussStr p) {
    if (p.len == 0) return false;
    if (p.data[0] == '/' || p.data[0] == '\\') return true;
    return p.len >= 3 && isalpha((unsigned char)p.data[0]) && p.data[1] == ':' && (p.data[2] == '\\' || p.data[2] == '/');
}
static inline MussStr muss_path_to_posix(MussStr p) {
    char* buf = (char*)muss_str_alloc((size_t)p.len + 1);
    for (int64_t i = 0; i < p.len; i++) buf[i] = (p.data[i] == '\\') ? '/' : p.data[i];
    buf[p.len] = '\0';
    return muss_str_lit(buf, p.len);
}
static inline MussStr muss_path_normalize(MussStr p) {
    if (p.len == 0) return muss_str_lit(".", 1);
    char* buf = (char*)muss_str_alloc((size_t)p.len + 1);
    int64_t len = 0;
    bool prev_sep = false;
    for (int64_t i = 0; i < p.len; i++) {
        char c = p.data[i];
        bool is_sep = (c == '/' || c == '\\');
        if (is_sep) {
            if (prev_sep) continue;
#ifdef _WIN32
            buf[len++] = '\\';
#else
            buf[len++] = '/';
#endif
            prev_sep = true;
        } else {
            buf[len++] = c;
            prev_sep = false;
        }
    }
    while (len > 1 && (buf[len - 1] == '/' || buf[len - 1] == '\\')) {
        if (len == 3 && buf[1] == ':') break;
        len--;
    }
    buf[len] = '\0';
    return muss_str_lit(buf, len);
}
static inline MussStr muss_path_with_ext(MussStr p, MussStr new_ext) {
    MussStr dir = muss_path_dirname(p);
    MussStr stem = muss_path_stem(p);
    MussStr ext = new_ext;
    if (ext.len > 0 && ext.data[0] != '.') ext = muss_str_concat(muss_str_lit(".", 1), ext);
    MussStr fname = muss_str_concat(stem, ext);
    if (dir.len == 1 && dir.data[0] == '.' && p.data[0] != '.') return fname;
    return muss_path_join(dir, fname);
}

static inline double muss_time_now_us(void) {
#ifdef _WIN32
    static LARGE_INTEGER freq = {0};
    if (freq.QuadPart == 0) QueryPerformanceFrequency(&freq);
    LARGE_INTEGER cnt;
    QueryPerformanceCounter(&cnt);
    return (double)cnt.QuadPart * 1000000.0 / (double)freq.QuadPart;
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec * 1000000.0 + (double)ts.tv_nsec / 1000.0;
#endif
}
static inline double muss_time_now_ms(void) { return muss_time_now_us() / 1000.0; }
static inline int64_t muss_time_now_ns(void) { return (int64_t)(muss_time_now_us() * 1000.0); }
static inline int64_t muss_time_epoch_sec(void) { return (int64_t)time(NULL); }
static inline MussStr muss_time_iso_utc(void) {
    time_t now = time(NULL);
    struct tm tmv;
#ifdef _WIN32
    gmtime_s(&tmv, &now);
#else
    gmtime_r(&now, &tmv);
#endif
    char buf[32];
    int n = snprintf(buf, sizeof(buf), "%04d-%02d-%02dT%02d:%02d:%02dZ",
                     tmv.tm_year + 1900, tmv.tm_mon + 1, tmv.tm_mday,
                     tmv.tm_hour, tmv.tm_min, tmv.tm_sec);
    return muss_str_copy_len(buf, n);
}
static inline MussStr muss_time_format_duration(double ms) {
    char buf[64];
    int n;
    if (ms < 1.0) n = snprintf(buf, sizeof(buf), "%.1fus", ms * 1000.0);
    else if (ms < 1000.0) n = snprintf(buf, sizeof(buf), "%.2fms", ms);
    else if (ms < 60000.0) n = snprintf(buf, sizeof(buf), "%.2fs", ms / 1000.0);
    else {
        int64_t total_s = (int64_t)(ms / 1000.0);
        n = snprintf(buf, sizeof(buf), "%lldm%llds", (long long)(total_s / 60), (long long)(total_s % 60));
    }
    return muss_str_copy_len(buf, n);
}
static inline void muss_time_sleep_ms(int64_t ms) {
    if (ms <= 0) return;
#ifdef _WIN32
    Sleep((DWORD)ms);
#else
    struct timespec req;
    req.tv_sec = ms / 1000;
    req.tv_nsec = (ms % 1000) * 1000000L;
    nanosleep(&req, NULL);
#endif
}

/* ============ Cross-Platform os module ============ */
static inline MussStr muss_sys_os_name(void) {
#ifdef _WIN32
    return muss_str_lit("windows", 7);
#elif defined(__APPLE__)
    return muss_str_lit("macos", 5);
#else
    return muss_str_lit("linux", 5);
#endif
}
static inline MussStr muss_os_name(void) { return muss_sys_os_name(); }
static inline MussStr muss_os_arch(void) {
#if defined(__x86_64__) || defined(_M_X64)
    return muss_str_lit("x86_64", 6);
#elif defined(__aarch64__) || defined(_M_ARM64)
    return muss_str_lit("aarch64", 7);
#elif defined(__i386__) || defined(_M_IX86)
    return muss_str_lit("x86", 3);
#elif defined(__arm__) || defined(_M_ARM)
    return muss_str_lit("arm", 3);
#else
    return muss_str_lit("unknown", 7);
#endif
}
static inline bool muss_os_is_windows(void) {
#ifdef _WIN32
    return true;
#else
    return false;
#endif
}
static inline bool muss_os_is_macos(void) {
#ifdef __APPLE__
    return true;
#else
    return false;
#endif
}
static inline bool muss_os_is_linux(void) {
#if defined(__linux__) && !defined(__ANDROID__)
    return true;
#else
    return false;
#endif
}
static inline bool muss_os_is_unix(void) {
#ifndef _WIN32
    return true;
#else
    return false;
#endif
}
static inline MussStr muss_os_path_sep(void) {
#ifdef _WIN32
    return muss_str_lit("\\", 1);
#else
    return muss_str_lit("/", 1);
#endif
}
static inline MussStr muss_os_line_ending(void) {
#ifdef _WIN32
    return muss_str_lit("\r\n", 2);
#else
    return muss_str_lit("\n", 1);
#endif
}
static inline int64_t muss_os_pid(void) {
#ifdef _WIN32
    return (int64_t)_getpid();
#else
    return (int64_t)getpid();
#endif
}
static inline bool muss_os_chdir(MussStr path) {
#ifdef _WIN32
    return _chdir(path.data) == 0;
#else
    return chdir(path.data) == 0;
#endif
}
static inline MussStr muss_os_env_or(MussStr key, MussStr fallback) {
    const char* v = getenv(key.data);
    return (v && v[0] != '\0') ? muss_str_cstr(v) : fallback;
}
static inline bool muss_os_set_env(MussStr key, MussStr val) {
#ifdef _WIN32
    return _putenv_s(key.data, val.data) == 0;
#else
    return setenv(key.data, val.data, 1) == 0;
#endif
}
static inline MussStr muss_os_home_dir(void) {
#ifdef _WIN32
    const char* h = getenv("USERPROFILE");
    if (h && h[0]) return muss_str_cstr(h);
#endif
    const char* h2 = getenv("HOME");
    return (h2 && h2[0]) ? muss_str_cstr(h2) : muss_str_lit(".", 1);
}
static inline MussStr muss_os_temp_dir(void) {
#ifdef _WIN32
    const char* t = getenv("TEMP");
    if (t && t[0]) return muss_str_cstr(t);
    const char* t2 = getenv("TMP");
    if (t2 && t2[0]) return muss_str_cstr(t2);
    return muss_str_lit("C:\\Temp", 7);
#else
    const char* t = getenv("TMPDIR");
    if (t && t[0]) return muss_str_cstr(t);
    return muss_str_lit("/tmp", 4);
#endif
}
static inline MussStr muss_os_exec_output(MussStr cmd) {
#ifdef _WIN32
    FILE* p = _popen(cmd.data, "r");
#else
    FILE* p = popen(cmd.data, "r");
#endif
    if (!p) return muss_str_lit("", 0);
    int64_t cap = 512, len = 0;
    char* buf = (char*)malloc((size_t)cap);
    size_t n;
    char chunk[256];
    while ((n = fread(chunk, 1, sizeof(chunk), p)) > 0) {
        while (len + (int64_t)n + 1 > cap) { cap *= 2; buf = (char*)realloc(buf, (size_t)cap); }
        memcpy(buf + len, chunk, n);
        len += (int64_t)n;
    }
#ifdef _WIN32
    _pclose(p);
#else
    pclose(p);
#endif
    buf[len] = '\0';
    return muss_str_lit(buf, len);
}

static inline MussStr muss_sys_env(MussStr key) {
    const char* v = getenv(key.data);
    return v ? muss_str_cstr(v) : muss_str_lit("", 0);
}
static inline MussStr muss_sys_cwd(void) {
    char buf[1024];
#ifdef _WIN32
    if (_getcwd(buf, sizeof(buf))) return muss_str_cstr(buf);
#else
    if (getcwd(buf, sizeof(buf))) return muss_str_cstr(buf);
#endif
    return muss_str_lit(".", 1);
}
static inline int64_t muss_sys_exec(MussStr cmd) { return (int64_t)system(cmd.data); }
static inline void muss_sys_exit(int64_t code) { exit((int)code); }
static inline int64_t muss_sys_cpu_count(void) {
#ifdef _WIN32
    SYSTEM_INFO si; GetSystemInfo(&si);
    return (int64_t)si.dwNumberOfProcessors;
#else
    long n = sysconf(_SC_NPROCESSORS_ONLN);
    return n > 0 ? (int64_t)n : 1;
#endif
}
static inline MussStr muss_os_cwd(void) { return muss_sys_cwd(); }
static inline int64_t muss_os_cpu_count(void) { return muss_sys_cpu_count(); }
static inline int64_t muss_os_exec(MussStr cmd) { return muss_sys_exec(cmd); }
static inline void muss_os_exit(int64_t code) { muss_sys_exit(code); }
static inline MussStr muss_os_env(MussStr key) { return muss_sys_env(key); }

/* ============ Pure C11 crypto module (SHA-256, CRC-32, FNV-1a, UUID v4) ============ */
static inline int64_t muss_crypto_fnv1a(MussStr s) {
    uint64_t h = 14695981039346656037ULL;
    for (int64_t i = 0; i < s.len; i++) {
        h ^= (unsigned char)s.data[i];
        h *= 1099511628211ULL;
    }
    return (int64_t)h;
}
static inline int64_t muss_crypto_crc32(MussStr s) {
    uint32_t crc = 0xFFFFFFFFu;
    for (int64_t i = 0; i < s.len; i++) {
        crc ^= (unsigned char)s.data[i];
        for (int j = 0; j < 8; j++) {
            uint32_t mask = -(crc & 1u);
            crc = (crc >> 1) ^ (0xEDB88320u & mask);
        }
    }
    return (int64_t)(uint64_t)(~crc);
}
static inline uint32_t muss_sha_rotr(uint32_t x, uint32_t n) { return (x >> n) | (x << (32 - n)); }
static inline MussStr muss_crypto_sha256(MussStr input) {
    static const uint32_t K[64] = {
        0x428a2f98u,0x71374491u,0xb5c0fbcfu,0xe9b5dba5u,0x3956c25bu,0x59f111f1u,0x923f82a4u,0xab1c5ed5u,
        0xd807aa98u,0x12835b01u,0x243185beu,0x550c7dc3u,0x72be5d74u,0x80deb1feu,0x9bdc06a7u,0xc19bf174u,
        0xe49b69c1u,0xefbe4786u,0x0fc19dc6u,0x240ca1ccu,0x2de92c6fu,0x4a7484aau,0x5cb0a9dcu,0x76f988dau,
        0x983e5152u,0xa831c66du,0xb00327c8u,0xbf597fc7u,0xc6e00bf3u,0xd5a79147u,0x06ca6351u,0x14292967u,
        0x27b70a85u,0x2e1b2138u,0x4d2c6dfcu,0x53380d13u,0x650a7354u,0x766a0abbu,0x81c2c92eu,0x92722c85u,
        0xa2bfe8a1u,0xa81a664bu,0xc24b8b70u,0xc76c51a3u,0xd192e819u,0xd6990624u,0xf40e3585u,0x106aa070u,
        0x19a4c116u,0x1e376c08u,0x2748774cu,0x34b0bcb5u,0x391c0cb3u,0x4ed8aa4au,0x5b9cca4fu,0x682e6ff3u,
        0x748f82eeu,0x78a5636fu,0x84c87814u,0x8cc70208u,0x90befffau,0xa4506cebu,0xbef9a3f7u,0xc67178f2u
    };
    uint32_t h[8] = {
        0x6a09e667u,0xbb67ae85u,0x3c6ef372u,0xa54ff53au,
        0x510e527fu,0x9b05688cu,0x1f83d9abu,0x5be0cd19u
    };
    uint64_t bitlen = (uint64_t)input.len * 8ULL;
    size_t padded = (size_t)input.len + 1 + 8;
    padded = (padded + 63u) & ~63u;
    uint8_t* msg = (uint8_t*)calloc(padded, 1);
    if (input.len > 0) memcpy(msg, input.data, (size_t)input.len);
    msg[input.len] = 0x80;
    for (int i = 0; i < 8; i++) msg[padded - 1 - i] = (uint8_t)((bitlen >> (i * 8)) & 0xFFu);

    for (size_t off = 0; off < padded; off += 64) {
        uint32_t w[64];
        for (int i = 0; i < 16; i++) {
            w[i] = ((uint32_t)msg[off + i * 4] << 24)
                 | ((uint32_t)msg[off + i * 4 + 1] << 16)
                 | ((uint32_t)msg[off + i * 4 + 2] << 8)
                 | ((uint32_t)msg[off + i * 4 + 3]);
        }
        for (int i = 16; i < 64; i++) {
            uint32_t s0 = muss_sha_rotr(w[i - 15], 7) ^ muss_sha_rotr(w[i - 15], 18) ^ (w[i - 15] >> 3);
            uint32_t s1 = muss_sha_rotr(w[i - 2], 17) ^ muss_sha_rotr(w[i - 2], 19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16] + s0 + w[i - 7] + s1;
        }
        uint32_t a=h[0],b=h[1],c=h[2],d=h[3],e=h[4],f=h[5],g=h[6],hh=h[7];
        for (int i = 0; i < 64; i++) {
            uint32_t S1 = muss_sha_rotr(e, 6) ^ muss_sha_rotr(e, 11) ^ muss_sha_rotr(e, 25);
            uint32_t ch = (e & f) ^ ((~e) & g);
            uint32_t temp1 = hh + S1 + ch + K[i] + w[i];
            uint32_t S0 = muss_sha_rotr(a, 2) ^ muss_sha_rotr(a, 13) ^ muss_sha_rotr(a, 22);
            uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
            uint32_t temp2 = S0 + maj;
            hh=g; g=f; f=e; e=d+temp1; d=c; c=b; b=a; a=temp1+temp2;
        }
        h[0]+=a; h[1]+=b; h[2]+=c; h[3]+=d; h[4]+=e; h[5]+=f; h[6]+=g; h[7]+=hh;
    }
    free(msg);
    char hex[65];
    static const char* hd = "0123456789abcdef";
    for (int i = 0; i < 8; i++) {
        for (int j = 0; j < 4; j++) {
            uint8_t byte = (uint8_t)((h[i] >> (24 - j * 8)) & 0xFFu);
            hex[i * 8 + j * 2] = hd[byte >> 4];
            hex[i * 8 + j * 2 + 1] = hd[byte & 0x0Fu];
        }
    }
    hex[64] = '\0';
    return muss_str_copy_len(hex, 64);
}
static inline uint64_t muss_rand_u64(void);
static inline MussStr muss_crypto_random_hex(int64_t nbytes) {
    if (nbytes <= 0) return muss_str_lit("", 0);
    static const char* hd = "0123456789abcdef";
    int64_t out_len = nbytes * 2;
    char* buf = (char*)muss_str_alloc((size_t)out_len + 1);
    for (int64_t i = 0; i < nbytes; i++) {
        uint8_t b = (uint8_t)(muss_rand_u64() & 0xFFu);
        buf[i * 2] = hd[b >> 4];
        buf[i * 2 + 1] = hd[b & 0x0Fu];
    }
    buf[out_len] = '\0';
    return muss_str_lit(buf, out_len);
}
static inline MussStr muss_crypto_uuid4(void) {
    uint64_t r1 = muss_rand_u64() ^ (uint64_t)muss_time_now_ns();
    uint64_t r2 = muss_rand_u64() ^ ((uint64_t)muss_os_pid() << 16);
    uint8_t b[16];
    for (int i = 0; i < 8; i++) { b[i] = (uint8_t)((r1 >> (i * 8)) & 0xFFu); b[i + 8] = (uint8_t)((r2 >> (i * 8)) & 0xFFu); }
    b[6] = (b[6] & 0x0Fu) | 0x40u;
    b[8] = (b[8] & 0x3Fu) | 0x80u;
    char buf[40];
    int n = snprintf(buf, sizeof(buf),
        "%02x%02x%02x%02x-%02x%02x-%02x%02x-%02x%02x-%02x%02x%02x%02x%02x%02x",
        b[0],b[1],b[2],b[3],b[4],b[5],b[6],b[7],b[8],b[9],b[10],b[11],b[12],b[13],b[14],b[15]);
    return muss_str_copy_len(buf, n);
}

/* ============ encoding module (Base64, Hex, URL) ============ */
static inline MussStr muss_enc_base64_encode(MussStr s) {
    static const char T[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    int64_t out_len = ((s.len + 2) / 3) * 4;
    char* buf = (char*)muss_str_alloc((size_t)out_len + 1);
    int64_t i = 0, j = 0;
    while (i < s.len) {
        uint32_t a = (unsigned char)s.data[i++];
        uint32_t b = (i < s.len) ? (unsigned char)s.data[i++] : 0;
        uint32_t c = (i < s.len) ? (unsigned char)s.data[i++] : 0;
        int pad = (s.len % 3 == 1 && i >= s.len) ? 2 : ((s.len % 3 == 2 && i >= s.len) ? 1 : 0);
        uint32_t triple = (a << 16) | (b << 8) | c;
        buf[j++] = T[(triple >> 18) & 0x3Fu];
        buf[j++] = T[(triple >> 12) & 0x3Fu];
        buf[j++] = (pad >= 2) ? '=' : T[(triple >> 6) & 0x3Fu];
        buf[j++] = (pad >= 1) ? '=' : T[triple & 0x3Fu];
    }
    buf[j] = '\0';
    return muss_str_lit(buf, j);
}
static inline int muss_b64_val(unsigned char c) {
    if (c >= 'A' && c <= 'Z') return c - 'A';
    if (c >= 'a' && c <= 'z') return c - 'a' + 26;
    if (c >= '0' && c <= '9') return c - '0' + 52;
    if (c == '+') return 62;
    if (c == '/') return 63;
    return -1;
}
static inline MussStr muss_enc_base64_decode(MussStr s) {
    char* buf = (char*)muss_str_alloc((size_t)s.len + 1);
    int64_t len = 0;
    int val = 0, valb = -8;
    for (int64_t i = 0; i < s.len; i++) {
        unsigned char c = (unsigned char)s.data[i];
        if (c == '=') break;
        int d = muss_b64_val(c);
        if (d < 0) continue;
        val = (val << 6) + d;
        valb += 6;
        if (valb >= 0) {
            buf[len++] = (char)((val >> valb) & 0xFF);
            valb -= 8;
        }
    }
    buf[len] = '\0';
    return muss_str_lit(buf, len);
}
static inline MussStr muss_enc_hex_encode(MussStr s) {
    static const char* hd = "0123456789abcdef";
    char* buf = (char*)muss_str_alloc((size_t)(s.len * 2) + 1);
    for (int64_t i = 0; i < s.len; i++) {
        unsigned char c = (unsigned char)s.data[i];
        buf[i * 2] = hd[c >> 4];
        buf[i * 2 + 1] = hd[c & 0x0Fu];
    }
    buf[s.len * 2] = '\0';
    return muss_str_lit(buf, s.len * 2);
}
static inline int muss_hex_nib(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}
static inline MussStr muss_enc_hex_decode(MussStr s) {
    char* buf = (char*)muss_str_alloc((size_t)(s.len / 2) + 2);
    int64_t len = 0;
    for (int64_t i = 0; i + 1 < s.len; i += 2) {
        int hi = muss_hex_nib(s.data[i]);
        int lo = muss_hex_nib(s.data[i + 1]);
        if (hi < 0 || lo < 0) break;
        buf[len++] = (char)((hi << 4) | lo);
    }
    buf[len] = '\0';
    return muss_str_lit(buf, len);
}
static inline MussStr muss_enc_url_encode(MussStr s) {
    static const char* hd = "0123456789ABCDEF";
    char* buf = (char*)muss_str_alloc((size_t)(s.len * 3) + 1);
    int64_t len = 0;
    for (int64_t i = 0; i < s.len; i++) {
        unsigned char c = (unsigned char)s.data[i];
        if (isalnum(c) || c == '-' || c == '_' || c == '.' || c == '~') {
            buf[len++] = (char)c;
        } else {
            buf[len++] = '%';
            buf[len++] = hd[c >> 4];
            buf[len++] = hd[c & 0x0Fu];
        }
    }
    buf[len] = '\0';
    return muss_str_lit(buf, len);
}
static inline MussStr muss_enc_url_decode(MussStr s) {
    char* buf = (char*)muss_str_alloc((size_t)s.len + 1);
    int64_t len = 0;
    for (int64_t i = 0; i < s.len; i++) {
        if (s.data[i] == '+') { buf[len++] = ' '; }
        else if (s.data[i] == '%' && i + 2 < s.len) {
            int hi = muss_hex_nib(s.data[i + 1]);
            int lo = muss_hex_nib(s.data[i + 2]);
            if (hi >= 0 && lo >= 0) { buf[len++] = (char)((hi << 4) | lo); i += 2; }
            else buf[len++] = s.data[i];
        } else {
            buf[len++] = s.data[i];
        }
    }
    buf[len] = '\0';
    return muss_str_lit(buf, len);
}

/* ============ Cross-Platform term module (ANSI + Win VT100) ============ */
static inline bool muss_term_enable_ansi(void) {
#ifdef _WIN32
    HANDLE h = GetStdHandle(STD_OUTPUT_HANDLE);
    if (h == INVALID_HANDLE_VALUE) return false;
    DWORD mode = 0;
    if (!GetConsoleMode(h, &mode)) return false;
    return SetConsoleMode(h, mode | 0x0004u) != 0;
#else
    return true;
#endif
}
static inline bool muss_term_is_tty(void) {
#ifdef _WIN32
    return _isatty(_fileno(stdout)) != 0;
#else
    return isatty(STDOUT_FILENO) != 0;
#endif
}
static inline MussStr muss_term_wrap(const char* code, MussStr s) {
    return muss_str_concat(muss_str_concat(muss_str_cstr(code), s), muss_str_lit("\x1b[0m", 4));
}
static inline MussStr muss_term_red(MussStr s) { return muss_term_wrap("\x1b[31m", s); }
static inline MussStr muss_term_green(MussStr s) { return muss_term_wrap("\x1b[32m", s); }
static inline MussStr muss_term_yellow(MussStr s) { return muss_term_wrap("\x1b[33m", s); }
static inline MussStr muss_term_blue(MussStr s) { return muss_term_wrap("\x1b[34m", s); }
static inline MussStr muss_term_magenta(MussStr s) { return muss_term_wrap("\x1b[35m", s); }
static inline MussStr muss_term_cyan(MussStr s) { return muss_term_wrap("\x1b[36m", s); }
static inline MussStr muss_term_gray(MussStr s) { return muss_term_wrap("\x1b[90m", s); }
static inline MussStr muss_term_bold(MussStr s) { return muss_term_wrap("\x1b[1m", s); }
static inline MussStr muss_term_dim(MussStr s) { return muss_term_wrap("\x1b[2m", s); }
static inline MussStr muss_term_underline(MussStr s) { return muss_term_wrap("\x1b[4m", s); }
static inline MussStr muss_term_strip_ansi(MussStr s) {
    char* buf = (char*)muss_str_alloc((size_t)s.len + 1);
    int64_t len = 0;
    for (int64_t i = 0; i < s.len; i++) {
        if (s.data[i] == '\x1b' && i + 1 < s.len && s.data[i + 1] == '[') {
            i += 2;
            while (i < s.len && !((s.data[i] >= 'A' && s.data[i] <= 'Z') || (s.data[i] >= 'a' && s.data[i] <= 'z'))) i++;
            continue;
        }
        buf[len++] = s.data[i];
    }
    buf[len] = '\0';
    return muss_str_lit(buf, len);
}

static inline void muss_rand_seed(int64_t s) { muss_rng_state = (uint64_t)s + 0x9E3779B97F4A7C15ULL; }
static inline uint64_t muss_rand_u64(void) {
    uint64_t z = (muss_rng_state += 0x9E3779B97F4A7C15ULL);
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
    return z ^ (z >> 31);
}
static inline int64_t muss_rand_int_range(int64_t lo, int64_t hi) {
    if (hi <= lo) return lo;
    uint64_t span = (uint64_t)(hi - lo + 1);
    return lo + (int64_t)(muss_rand_u64() % span);
}
static inline double muss_rand_float01(void) {
    return (double)(muss_rand_u64() >> 11) * (1.0 / 9007199254740992.0);
}
static inline bool muss_rand_chance(double p) { return muss_rand_float01() < p; }
"#;

pub fn emit_list_type(ty: &Type) -> String {
    let m = ty.c_mangle();
    let ct = ty.c_type();
    let mut s = format!(
        r#"
typedef struct {{
    {ct}* data;
    int64_t len;
    int64_t cap;
}} MussList_{m};

static inline MussList_{m} muss_list_{m}_new(int64_t cap) {{
    MussList_{m} l;
    l.len = 0;
    l.cap = cap > 0 ? cap : 8;
    l.data = ({ct}*)malloc((size_t)l.cap * sizeof({ct}));
    return l;
}}
static inline void muss_list_{m}_push(MussList_{m}* l, {ct} v) {{
    if (l->len >= l->cap) {{
        l->cap *= 2;
        l->data = ({ct}*)realloc(l->data, (size_t)l->cap * sizeof({ct}));
    }}
    l->data[l->len++] = v;
}}
static inline {ct} muss_list_{m}_pop(MussList_{m}* l) {{
    if (l->len <= 0) {{ fprintf(stderr, "Muss panic: pop from empty list\n"); exit(1); }}
    return l->data[--l->len];
}}
static inline {ct} muss_list_{m}_get(MussList_{m} l, int64_t idx) {{
    if (idx < 0) idx += l.len;
    MUSS_BOUNDS_CHECK(idx, l.len);
    return l.data[idx];
}}
static inline void muss_list_{m}_set(MussList_{m}* l, int64_t idx, {ct} v) {{
    if (idx < 0) idx += l->len;
    MUSS_BOUNDS_CHECK(idx, l->len);
    l->data[idx] = v;
}}
static inline int64_t muss_list_{m}_len(MussList_{m} l) {{ return l.len; }}
static inline bool muss_list_{m}_is_empty(MussList_{m} l) {{ return l.len == 0; }}
static inline void muss_list_{m}_clear(MussList_{m}* l) {{ l->len = 0; }}
static inline void muss_list_{m}_reverse(MussList_{m}* l) {{
    for (int64_t i = 0, j = l->len - 1; i < j; i++, j--) {{
        {ct} tmp = l->data[i]; l->data[i] = l->data[j]; l->data[j] = tmp;
    }}
}}
static inline MussList_{m} muss_list_{m}_slice(MussList_{m} l, int64_t start, int64_t end) {{
    if (start < 0) start += l.len;
    if (end < 0) end += l.len;
    if (start < 0) start = 0;
    if (end > l.len) end = l.len;
    if (end <= start) return muss_list_{m}_new(4);
    int64_t n = end - start;
    MussList_{m} r = muss_list_{m}_new(n);
    memcpy(r.data, l.data + start, (size_t)n * sizeof({ct}));
    r.len = n;
    return r;
}}
"#,
        m = m,
        ct = ct
    );

    // Add contains / sort / join for primitive element types
    match ty {
        Type::Int => {
            s.push_str(
                r#"static int muss_cmp_i64(const void* a, const void* b) {
    int64_t x = *(const int64_t*)a, y = *(const int64_t*)b;
    return (x > y) - (x < y);
}
static inline void muss_list_i64_sort(MussList_i64* l) {
    if (l->len > 1) qsort(l->data, (size_t)l->len, sizeof(int64_t), muss_cmp_i64);
}
static inline bool muss_list_i64_contains(MussList_i64 l, int64_t v) {
    for (int64_t i = 0; i < l.len; i++) if (l.data[i] == v) return true;
    return false;
}
"#,
            );
        }
        Type::Float => {
            s.push_str(
                r#"static int muss_cmp_f64(const void* a, const void* b) {
    double x = *(const double*)a, y = *(const double*)b;
    return (x > y) - (x < y);
}
static inline void muss_list_f64_sort(MussList_f64* l) {
    if (l->len > 1) qsort(l->data, (size_t)l->len, sizeof(double), muss_cmp_f64);
}
static inline bool muss_list_f64_contains(MussList_f64 l, double v) {
    for (int64_t i = 0; i < l.len; i++) if (l.data[i] == v) return true;
    return false;
}
"#,
            );
        }
        Type::Str => {
            s.push_str(
                r#"static int muss_cmp_str(const void* a, const void* b) {
    return muss_str_cmp(*(const MussStr*)a, *(const MussStr*)b);
}
static inline void muss_list_str_sort(MussList_str* l) {
    if (l->len > 1) qsort(l->data, (size_t)l->len, sizeof(MussStr), muss_cmp_str);
}
static inline bool muss_list_str_contains(MussList_str l, MussStr v) {
    for (int64_t i = 0; i < l.len; i++) if (muss_str_eq(l.data[i], v)) return true;
    return false;
}
static inline MussStr muss_list_str_join(MussList_str l, MussStr sep) {
    if (l.len == 0) return muss_str_lit("", 0);
    int64_t total = sep.len * (l.len - 1);
    for (int64_t i = 0; i < l.len; i++) total += l.data[i].len;
    char* buf = (char*)malloc((size_t)total + 1);
    int64_t off = 0;
    for (int64_t i = 0; i < l.len; i++) {
        if (i > 0 && sep.len > 0) { memcpy(buf + off, sep.data, (size_t)sep.len); off += sep.len; }
        if (l.data[i].len > 0) { memcpy(buf + off, l.data[i].data, (size_t)l.data[i].len); off += l.data[i].len; }
    }
    buf[off] = '\0';
    return muss_str_lit(buf, off);
}
"#,
            );
        }
        _ => {}
    }

    s
}

pub const MUSS_RUNTIME_STR_SPLIT_AND_SYS: &str = r#"
static inline MussList_str muss_str_split(MussStr s, MussStr sep) {
    MussList_str out = muss_list_str_new(8);
    if (sep.len == 0) {
        muss_list_str_push(&out, s);
        return out;
    }
    const char* cur = s.data;
    const char* end = s.data + s.len;
    while (cur <= end) {
        const char* p = strstr(cur, sep.data);
        if (!p || p > end) {
            muss_list_str_push(&out, muss_str_copy_len(cur, (int64_t)(end - cur)));
            break;
        }
        muss_list_str_push(&out, muss_str_copy_len(cur, (int64_t)(p - cur)));
        cur = p + sep.len;
    }
    return out;
}
static inline MussStr muss_str_join(MussStr sep, MussList_str l) {
    return muss_list_str_join(l, sep);
}
static inline MussList_str muss_sys_args(void) {
    MussList_str out = muss_list_str_new(muss_g_argc > 0 ? muss_g_argc : 4);
    for (int i = 0; i < muss_g_argc; i++) {
        muss_list_str_push(&out, muss_str_cstr(muss_g_argv[i]));
    }
    return out;
}
static inline MussList_str muss_fs_list_dir(MussStr dir) {
    MussList_str out = muss_list_str_new(16);
#ifdef _WIN32
    MussStr pat = muss_path_join(dir, muss_str_lit("*", 1));
    WIN32_FIND_DATAA fd;
    HANDLE h = FindFirstFileA(pat.data, &fd);
    if (h != INVALID_HANDLE_VALUE) {
        do {
            if (strcmp(fd.cFileName, ".") != 0 && strcmp(fd.cFileName, "..") != 0) {
                muss_list_str_push(&out, muss_str_cstr(fd.cFileName));
            }
        } while (FindNextFileA(h, &fd));
        FindClose(h);
    }
#else
    DIR* d = opendir(dir.data);
    if (d) {
        struct dirent* ent;
        while ((ent = readdir(d)) != NULL) {
            if (strcmp(ent->d_name, ".") != 0 && strcmp(ent->d_name, "..") != 0) {
                muss_list_str_push(&out, muss_str_cstr(ent->d_name));
            }
        }
        closedir(d);
    }
#endif
    return out;
}
static inline MussList_str muss_fs_read_lines(MussStr path) {
    MussStr data = muss_fs_read_file(path);
    MussList_str out = muss_list_str_new(16);
    if (data.len == 0) return out;
    int64_t start = 0;
    for (int64_t i = 0; i < data.len; i++) {
        if (data.data[i] == '\n') {
            int64_t end = (i > start && data.data[i - 1] == '\r') ? (i - 1) : i;
            muss_list_str_push(&out, muss_str_copy_len(data.data + start, end - start));
            start = i + 1;
        }
    }
    if (start < data.len) {
        int64_t end = (data.len > start && data.data[data.len - 1] == '\r') ? (data.len - 1) : data.len;
        muss_list_str_push(&out, muss_str_copy_len(data.data + start, end - start));
    }
    return out;
}
static inline bool muss_fs_write_lines(MussStr path, MussList_str lines) {
    FILE* f = fopen(path.data, "wb");
    if (!f) return false;
    for (int64_t i = 0; i < lines.len; i++) {
        fwrite(lines.data[i].data, 1, (size_t)lines.data[i].len, f);
        fputc('\n', f);
    }
    fclose(f);
    return true;
}
static inline MussList_str muss_csv_parse_line(MussStr line) {
    MussList_str out = muss_list_str_new(8);
    int64_t i = 0;
    while (i <= line.len) {
        int64_t cap = 32, flen = 0;
        char* buf = (char*)malloc((size_t)cap);
        if (i < line.len && line.data[i] == '"') {
            i++;
            while (i < line.len) {
                char c = line.data[i++];
                if (c == '"') {
                    if (i < line.len && line.data[i] == '"') {
                        i++;
                    } else {
                        break;
                    }
                }
                if (flen + 2 >= cap) { cap *= 2; buf = (char*)realloc(buf, (size_t)cap); }
                buf[flen++] = c;
            }
            while (i < line.len && line.data[i] != ',') i++;
        } else {
            while (i < line.len && line.data[i] != ',') {
                if (flen + 2 >= cap) { cap *= 2; buf = (char*)realloc(buf, (size_t)cap); }
                buf[flen++] = line.data[i++];
            }
        }
        buf[flen] = '\0';
        muss_list_str_push(&out, muss_str_lit(buf, flen));
        if (i < line.len && line.data[i] == ',') { i++; continue; }
        break;
    }
    return out;
}
static inline MussStr muss_csv_stringify_line(MussList_str fields) {
    MussStr out = muss_str_lit("", 0);
    for (int64_t i = 0; i < fields.len; i++) {
        if (i > 0) out = muss_str_concat(out, muss_str_lit(",", 1));
        MussStr f = fields.data[i];
        bool need_q = false;
        for (int64_t j = 0; j < f.len; j++) {
            if (f.data[j] == ',' || f.data[j] == '"' || f.data[j] == '\n') { need_q = true; break; }
        }
        if (need_q) {
            MussStr esc = muss_str_replace(f, muss_str_lit("\"", 1), muss_str_lit("\"\"", 2));
            out = muss_str_concat(out, muss_str_lit("\"", 1));
            out = muss_str_concat(out, esc);
            out = muss_str_concat(out, muss_str_lit("\"", 1));
        } else {
            out = muss_str_concat(out, f);
        }
    }
    return out;
}
"#;

pub const MUSS_SHARED_STATE_DEF: &str = r#"
int muss_g_argc = 0;
char** muss_g_argv = NULL;
uint64_t muss_rng_state = 0x9E3779B97F4A7C15ULL;
"#;

pub const MUSS_RUNTIME_BOOST: &str = r#"
MUSS_HOT static inline int64_t muss_boost_sum_int(MussList_i64 l) {
    int64_t acc = 0;
    const int64_t* p = l.data;
    int64_t n = l.len;
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static) reduction(+:acc) if(n >= 65536)
#elif defined(MUSS_OVERBOOST)
    #pragma GCC ivdep
#endif
    for (int64_t i = 0; i < n; i++) acc += p[i];
    return acc;
}

MUSS_HOT static inline double muss_boost_sum_float(MussList_f64 l) {
    double acc = 0.0;
    const double* p = l.data;
    int64_t n = l.len;
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static) reduction(+:acc) if(n >= 65536)
#elif defined(MUSS_OVERBOOST)
    #pragma GCC ivdep
#endif
    for (int64_t i = 0; i < n; i++) acc += p[i];
    return acc;
}

MUSS_HOT static inline double muss_boost_dot(MussList_f64 a, MussList_f64 b) {
    int64_t n = a.len < b.len ? a.len : b.len;
    double acc = 0.0;
    const double* pa = a.data;
    const double* pb = b.data;
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static) reduction(+:acc) if(n >= 65536)
#elif defined(MUSS_OVERBOOST)
    #pragma GCC ivdep
#endif
    for (int64_t i = 0; i < n; i++) acc += pa[i] * pb[i];
    return acc;
}

MUSS_HOT static inline MussList_f64 muss_boost_scale(MussList_f64 a, double k) {
    MussList_f64 out = muss_list_f64_new(a.len);
    out.len = a.len;
    const double* pa = a.data;
    double* po = out.data;
#ifdef MUSS_OVERBOOST
    #pragma GCC ivdep
#endif
    for (int64_t i = 0; i < a.len; i++) po[i] = pa[i] * k;
    return out;
}

MUSS_HOT static inline MussList_f64 muss_boost_add_vec(MussList_f64 a, MussList_f64 b) {
    int64_t n = a.len < b.len ? a.len : b.len;
    MussList_f64 out = muss_list_f64_new(n);
    out.len = n;
    const double* pa = a.data;
    const double* pb = b.data;
    double* po = out.data;
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static) if(n >= 65536)
#elif defined(MUSS_OVERBOOST)
    #pragma GCC ivdep
#endif
    for (int64_t i = 0; i < n; i++) po[i] = pa[i] + pb[i];
    return out;
}

MUSS_HOT static inline MussList_f64 muss_boost_mul_vec(MussList_f64 a, MussList_f64 b) {
    int64_t n = a.len < b.len ? a.len : b.len;
    MussList_f64 out = muss_list_f64_new(n);
    out.len = n;
    const double* pa = a.data;
    const double* pb = b.data;
    double* po = out.data;
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static) if(n >= 65536)
#elif defined(MUSS_OVERBOOST)
    #pragma GCC ivdep
#endif
    for (int64_t i = 0; i < n; i++) po[i] = pa[i] * pb[i];
    return out;
}

MUSS_HOT static inline MussList_f64 muss_boost_fma_vec(MussList_f64 a, MussList_f64 b, MussList_f64 c) {
    int64_t n = a.len < b.len ? a.len : b.len;
    if (c.len < n) n = c.len;
    MussList_f64 out = muss_list_f64_new(n);
    out.len = n;
    const double* pa = a.data;
    const double* pb = b.data;
    const double* pc = c.data;
    double* po = out.data;
#if defined(_OPENMP)
    #pragma omp parallel for schedule(static) if(n >= 65536)
#elif defined(MUSS_OVERBOOST)
    #pragma GCC ivdep
#endif
    for (int64_t i = 0; i < n; i++) po[i] = pa[i] * pb[i] + pc[i];
    return out;
}

MUSS_HOT static inline double muss_boost_norm(MussList_f64 a) {
    return sqrt(muss_boost_dot(a, a));
}

MUSS_HOT static inline double muss_boost_min_float(MussList_f64 a) {
    if (a.len == 0) return 0.0;
    double m = a.data[0];
    for (int64_t i = 1; i < a.len; i++) if (a.data[i] < m) m = a.data[i];
    return m;
}

MUSS_HOT static inline double muss_boost_max_float(MussList_f64 a) {
    if (a.len == 0) return 0.0;
    double m = a.data[0];
    for (int64_t i = 1; i < a.len; i++) if (a.data[i] > m) m = a.data[i];
    return m;
}

MUSS_HOT static inline int64_t muss_boost_min_int(MussList_i64 a) {
    if (a.len == 0) return 0;
    int64_t m = a.data[0];
    for (int64_t i = 1; i < a.len; i++) if (a.data[i] < m) m = a.data[i];
    return m;
}

MUSS_HOT static inline int64_t muss_boost_max_int(MussList_i64 a) {
    if (a.len == 0) return 0;
    int64_t m = a.data[0];
    for (int64_t i = 1; i < a.len; i++) if (a.data[i] > m) m = a.data[i];
    return m;
}

MUSS_HOT static inline MussList_f64 muss_boost_matmul(MussList_f64 a, MussList_f64 b, int64_t n) {
    if (n <= 0) return muss_list_f64_new(4);
    int64_t total = n * n;
    MussList_f64 c = muss_list_f64_new(total);
    c.len = total;
    memset(c.data, 0, (size_t)total * sizeof(double));
    const double* pa = a.data;
    const double* pb = b.data;
    double* pc = c.data;
#ifdef _OPENMP
    #pragma omp parallel for schedule(static) if(n >= 48)
#endif
    for (int64_t i = 0; i < n; i++) {
        for (int64_t k = 0; k < n; k++) {
            double aik = pa[i * n + k];
#ifdef MUSS_OVERBOOST
            #pragma GCC ivdep
#endif
            for (int64_t j = 0; j < n; j++) {
                pc[i * n + j] += aik * pb[k * n + j];
            }
        }
    }
    return c;
}

static inline int64_t muss_boost_threads(void) {
#ifdef _OPENMP
    return (int64_t)omp_get_max_threads();
#else
    return muss_sys_cpu_count();
#endif
}

static inline MussList_i64 muss_boost_fill_int(int64_t n, int64_t val) {
    MussList_i64 out = muss_list_i64_new(n);
    out.len = n;
    for (int64_t i = 0; i < n; i++) out.data[i] = val;
    return out;
}

static inline MussList_f64 muss_boost_fill_float(int64_t n, double val) {
    MussList_f64 out = muss_list_f64_new(n);
    out.len = n;
    for (int64_t i = 0; i < n; i++) out.data[i] = val;
    return out;
}

static inline MussList_i64 muss_boost_range_list(int64_t start, int64_t end) {
    int64_t n = end > start ? (end - start) : 0;
    MussList_i64 out = muss_list_i64_new(n);
    out.len = n;
    for (int64_t i = 0; i < n; i++) out.data[i] = start + i;
    return out;
}
"#;

pub fn emit_map_type(k: &Type, v: &Type) -> String {
    let km = k.c_mangle();
    let vm = v.c_mangle();
    let kc = k.c_type();
    let vc = v.c_type();
    let hash_fn = match k {
        Type::Int => "muss_hash_i64",
        Type::Float => "muss_hash_f64",
        Type::Bool => "muss_hash_bool",
        Type::Str => "muss_hash_str",
        _ => "muss_hash_i64",
    };
    let eq_expr = match k {
        Type::Str => "muss_str_eq(m->keys[idx], key)".to_string(),
        _ => "(m->keys[idx] == key)".to_string(),
    };
    let eq_expr_val = match k {
        Type::Str => "muss_str_eq(m.keys[idx], key)".to_string(),
        _ => "(m.keys[idx] == key)".to_string(),
    };

    format!(
        r#"
typedef struct {{
    {kc}* keys;
    {vc}* vals;
    uint8_t* states; /* 0=empty, 1=used, 2=tombstone */
    int64_t len;
    int64_t cap;
}} MussMap_{km}_{vm};

static inline MussMap_{km}_{vm} muss_map_{km}_{vm}_new(int64_t cap) {{
    MussMap_{km}_{vm} m;
    int64_t c = 16;
    while (c < cap * 2) c *= 2;
    m.cap = c;
    m.len = 0;
    m.keys = ({kc}*)calloc((size_t)c, sizeof({kc}));
    m.vals = ({vc}*)calloc((size_t)c, sizeof({vc}));
    m.states = (uint8_t*)calloc((size_t)c, sizeof(uint8_t));
    return m;
}}
static inline void muss_map_{km}_{vm}_set(MussMap_{km}_{vm}* m, {kc} key, {vc} val);
static inline void muss_map_{km}_{vm}_grow(MussMap_{km}_{vm}* m) {{
    MussMap_{km}_{vm} nm = muss_map_{km}_{vm}_new(m->cap);
    for (int64_t i = 0; i < m->cap; i++) {{
        if (m->states[i] == 1) muss_map_{km}_{vm}_set(&nm, m->keys[i], m->vals[i]);
    }}
    free(m->keys); free(m->vals); free(m->states);
    *m = nm;
}}
static inline void muss_map_{km}_{vm}_set(MussMap_{km}_{vm}* m, {kc} key, {vc} val) {{
    if ((m->len + 1) * 10 >= m->cap * 7) muss_map_{km}_{vm}_grow(m);
    uint64_t mask = (uint64_t)(m->cap - 1);
    uint64_t idx = {hash_fn}(key) & mask;
    int64_t first_tomb = -1;
    while (m->states[idx] != 0) {{
        if (m->states[idx] == 1 && {eq_expr}) {{ m->vals[idx] = val; return; }}
        if (m->states[idx] == 2 && first_tomb < 0) first_tomb = (int64_t)idx;
        idx = (idx + 1) & mask;
    }}
    if (first_tomb >= 0) idx = (uint64_t)first_tomb;
    m->keys[idx] = key;
    m->vals[idx] = val;
    m->states[idx] = 1;
    m->len++;
}}
static inline bool muss_map_{km}_{vm}_has(MussMap_{km}_{vm} m, {kc} key) {{
    uint64_t mask = (uint64_t)(m.cap - 1);
    uint64_t idx = {hash_fn}(key) & mask;
    while (m.states[idx] != 0) {{
        if (m.states[idx] == 1 && {eq_expr_val}) return true;
        idx = (idx + 1) & mask;
    }}
    return false;
}}
static inline {vc} muss_map_{km}_{vm}_get_or(MussMap_{km}_{vm} m, {kc} key, {vc} fallback) {{
    uint64_t mask = (uint64_t)(m.cap - 1);
    uint64_t idx = {hash_fn}(key) & mask;
    while (m.states[idx] != 0) {{
        if (m.states[idx] == 1 && {eq_expr_val}) return m.vals[idx];
        idx = (idx + 1) & mask;
    }}
    return fallback;
}}
static inline {vc} muss_map_{km}_{vm}_get(MussMap_{km}_{vm} m, {kc} key) {{
    {vc} zero; memset(&zero, 0, sizeof(zero));
    return muss_map_{km}_{vm}_get_or(m, key, zero);
}}
static inline void muss_map_{km}_{vm}_remove(MussMap_{km}_{vm}* m, {kc} key) {{
    uint64_t mask = (uint64_t)(m->cap - 1);
    uint64_t idx = {hash_fn}(key) & mask;
    while (m->states[idx] != 0) {{
        if (m->states[idx] == 1 && {eq_expr}) {{ m->states[idx] = 2; m->len--; return; }}
        idx = (idx + 1) & mask;
    }}
}}
static inline int64_t muss_map_{km}_{vm}_len(MussMap_{km}_{vm} m) {{ return m.len; }}
static inline void muss_map_{km}_{vm}_clear(MussMap_{km}_{vm}* m) {{
    memset(m->states, 0, (size_t)m->cap);
    m->len = 0;
}}
static inline MussList_{km} muss_map_{km}_{vm}_keys(MussMap_{km}_{vm} m) {{
    MussList_{km} out = muss_list_{km}_new(m.len > 0 ? m.len : 4);
    for (int64_t i = 0; i < m.cap; i++) {{
        if (m.states[i] == 1) muss_list_{km}_push(&out, m.keys[i]);
    }}
    return out;
}}
"#,
        km = km,
        vm = vm,
        kc = kc,
        vc = vc,
        hash_fn = hash_fn,
        eq_expr = eq_expr,
        eq_expr_val = eq_expr_val
    )
}

pub fn emit_opt_type(ty: &Type) -> String {
    let m = ty.c_mangle();
    let ct = ty.c_type();
    format!(
        r#"
typedef struct {{
    bool has_val;
    {ct} val;
}} MussOpt_{m};
static inline MussOpt_{m} muss_opt_{m}_some({ct} v) {{ MussOpt_{m} o; o.has_val = true; o.val = v; return o; }}
static inline MussOpt_{m} muss_opt_{m}_none(void) {{ MussOpt_{m} o; memset(&o, 0, sizeof(o)); o.has_val = false; return o; }}
"#,
        m = m,
        ct = ct
    )
}

pub fn emit_tuple_type(tys: &[Type]) -> String {
    let m = tys
        .iter()
        .map(|t| t.c_mangle())
        .collect::<Vec<_>>()
        .join("_");
    let mut fields = String::new();
    for (i, t) in tys.iter().enumerate() {
        fields.push_str(&format!("    {} f{};\n", t.c_type(), i));
    }
    if fields.is_empty() {
        fields.push_str("    int64_t _unit;\n");
    }
    format!(
        "\ntypedef struct {{\n{fields}}} MussTuple_{m};\n",
        fields = fields,
        m = m
    )
}

pub fn emit_set_type(ty: &Type) -> String {
    let m = ty.c_mangle();
    let ct = ty.c_type();
    let hash_fn = match ty {
        Type::Int => "muss_hash_i64",
        Type::Float => "muss_hash_f64",
        Type::Bool => "muss_hash_bool",
        Type::Str => "muss_hash_str",
        _ => "muss_hash_i64",
    };
    let eq_ptr = match ty {
        Type::Str => "muss_str_eq(s->items[idx], v)".to_string(),
        _ => "(s->items[idx] == v)".to_string(),
    };
    let eq_val = match ty {
        Type::Str => "muss_str_eq(s.items[idx], v)".to_string(),
        _ => "(s.items[idx] == v)".to_string(),
    };
    format!(
        r#"
typedef struct {{
    {ct}* items;
    uint8_t* states;
    int64_t len;
    int64_t cap;
}} MussSet_{m};
static inline MussSet_{m} muss_set_{m}_new(int64_t cap) {{
    MussSet_{m} s;
    int64_t c = 16;
    while (c < cap * 2) c *= 2;
    s.cap = c; s.len = 0;
    s.items = ({ct}*)calloc((size_t)c, sizeof({ct}));
    s.states = (uint8_t*)calloc((size_t)c, sizeof(uint8_t));
    return s;
}}
static inline void muss_set_{m}_add(MussSet_{m}* s, {ct} v);
static inline void muss_set_{m}_grow(MussSet_{m}* s) {{
    MussSet_{m} ns = muss_set_{m}_new(s->cap);
    for (int64_t i = 0; i < s->cap; i++) if (s->states[i] == 1) muss_set_{m}_add(&ns, s->items[i]);
    free(s->items); free(s->states); *s = ns;
}}
static inline void muss_set_{m}_add(MussSet_{m}* s, {ct} v) {{
    if ((s->len + 1) * 10 >= s->cap * 7) muss_set_{m}_grow(s);
    uint64_t mask = (uint64_t)(s->cap - 1);
    uint64_t idx = {hash_fn}(v) & mask;
    int64_t ft = -1;
    while (s->states[idx] != 0) {{
        if (s->states[idx] == 1 && {eq_ptr}) return;
        if (s->states[idx] == 2 && ft < 0) ft = (int64_t)idx;
        idx = (idx + 1) & mask;
    }}
    if (ft >= 0) idx = (uint64_t)ft;
    s->items[idx] = v; s->states[idx] = 1; s->len++;
}}
static inline bool muss_set_{m}_has(MussSet_{m} s, {ct} v) {{
    uint64_t mask = (uint64_t)(s.cap - 1);
    uint64_t idx = {hash_fn}(v) & mask;
    while (s.states[idx] != 0) {{
        if (s.states[idx] == 1 && {eq_val}) return true;
        idx = (idx + 1) & mask;
    }}
    return false;
}}
static inline void muss_set_{m}_remove(MussSet_{m}* s, {ct} v) {{
    uint64_t mask = (uint64_t)(s->cap - 1);
    uint64_t idx = {hash_fn}(v) & mask;
    while (s->states[idx] != 0) {{
        if (s->states[idx] == 1 && {eq_ptr}) {{ s->states[idx] = 2; s->len--; return; }}
        idx = (idx + 1) & mask;
    }}
}}
static inline int64_t muss_set_{m}_len(MussSet_{m} s) {{ return s.len; }}
static inline bool muss_set_{m}_is_empty(MussSet_{m} s) {{ return s.len == 0; }}
static inline void muss_set_{m}_clear(MussSet_{m}* s) {{ memset(s->states, 0, (size_t)s->cap); s->len = 0; }}
static inline MussList_{m} muss_set_{m}_to_list(MussSet_{m} s) {{
    MussList_{m} out = muss_list_{m}_new(s.len > 0 ? s.len : 4);
    for (int64_t i = 0; i < s.cap; i++) if (s.states[i] == 1) muss_list_{m}_push(&out, s.items[i]);
    return out;
}}
"#,
        m = m,
        ct = ct,
        hash_fn = hash_fn,
        eq_ptr = eq_ptr,
        eq_val = eq_val
    )
}

pub fn emit_fn_typedef(params: &[Type], ret: &Type) -> String {
    let ft = Type::Fn(params.to_vec(), Box::new(ret.clone()));
    let c_name = ft.c_type();
    let ret_c = ret.c_type();
    let p_str = if params.is_empty() {
        "void".to_string()
    } else {
        params.iter().map(|t| t.c_type()).collect::<Vec<_>>().join(", ")
    };
    format!("typedef {ret_c} (*{c_name})({p_str});\n")
}

pub const MUSS_RUNTIME_JSON: &str = r#"
static inline MussStr muss_json_escape(MussStr s) {
    int64_t cap = s.len + 16, len = 0;
    char* buf = (char*)malloc((size_t)cap);
    for (int64_t i = 0; i < s.len; i++) {
        unsigned char c = (unsigned char)s.data[i];
        while (len + 4 >= cap) { cap *= 2; buf = (char*)realloc(buf, (size_t)cap); }
        if (c == '"' || c == '\\') { buf[len++] = '\\'; buf[len++] = (char)c; }
        else if (c == '\n') { buf[len++] = '\\'; buf[len++] = 'n'; }
        else if (c == '\r') { buf[len++] = '\\'; buf[len++] = 'r'; }
        else if (c == '\t') { buf[len++] = '\\'; buf[len++] = 't'; }
        else { buf[len++] = (char)c; }
    }
    buf[len] = '\0';
    return muss_str_lit(buf, len);
}
static inline void muss_json_skip_ws(const char* s, int64_t n, int64_t* pos) {
    while (*pos < n && isspace((unsigned char)s[*pos])) (*pos)++;
}
static inline MussStr muss_json_read_string(const char* s, int64_t n, int64_t* pos) {
    if (*pos >= n || s[*pos] != '"') return muss_str_lit("", 0);
    (*pos)++;
    int64_t cap = 32, len = 0;
    char* buf = (char*)malloc((size_t)cap);
    while (*pos < n && s[*pos] != '"') {
        char c = s[(*pos)++];
        if (c == '\\' && *pos < n) {
            char e = s[(*pos)++];
            if (e == 'n') c = '\n';
            else if (e == 'r') c = '\r';
            else if (e == 't') c = '\t';
            else c = e;
        }
        if (len + 2 >= cap) { cap *= 2; buf = (char*)realloc(buf, (size_t)cap); }
        buf[len++] = c;
    }
    if (*pos < n && s[*pos] == '"') (*pos)++;
    buf[len] = '\0';
    return muss_str_lit(buf, len);
}
static inline MussStr muss_json_read_raw_val(const char* s, int64_t n, int64_t* pos) {
    muss_json_skip_ws(s, n, pos);
    if (*pos >= n) return muss_str_lit("", 0);
    if (s[*pos] == '"') return muss_json_read_string(s, n, pos);
    int64_t start = *pos;
    int depth = 0;
    bool in_str = false;
    while (*pos < n) {
        char c = s[*pos];
        if (in_str) {
            if (c == '\\' && *pos + 1 < n) { (*pos) += 2; continue; }
            if (c == '"') in_str = false;
            (*pos)++;
            continue;
        }
        if (c == '"') in_str = true;
        else if (c == '{' || c == '[') depth++;
        else if (c == '}' || c == ']') { if (depth == 0) break; depth--; }
        else if (c == ',' && depth == 0) break;
        (*pos)++;
    }
    return muss_str_trim(muss_str_copy_len(s + start, *pos - start));
}
static inline bool muss_json_is_valid(MussStr s) {
    int64_t p = 0;
    muss_json_skip_ws(s.data, s.len, &p);
    if (p >= s.len) return false;
    int braces = 0, brackets = 0;
    bool in_str = false;
    for (int64_t i = p; i < s.len; i++) {
        char c = s.data[i];
        if (in_str) {
            if (c == '\\') i++;
            else if (c == '"') in_str = false;
            continue;
        }
        if (c == '"') in_str = true;
        else if (c == '{') braces++;
        else if (c == '}') { braces--; if (braces < 0) return false; }
        else if (c == '[') brackets++;
        else if (c == ']') { brackets--; if (brackets < 0) return false; }
    }
    return !in_str && braces == 0 && brackets == 0;
}
static inline MussMap_str_str muss_json_parse_map(MussStr s) {
    MussMap_str_str m = muss_map_str_str_new(16);
    int64_t p = 0;
    muss_json_skip_ws(s.data, s.len, &p);
    if (p >= s.len || s.data[p] != '{') return m;
    p++;
    while (p < s.len) {
        muss_json_skip_ws(s.data, s.len, &p);
        if (p >= s.len || s.data[p] == '}') break;
        if (s.data[p] == ',') { p++; continue; }
        MussStr k = muss_json_read_string(s.data, s.len, &p);
        muss_json_skip_ws(s.data, s.len, &p);
        if (p < s.len && s.data[p] == ':') p++;
        MussStr v = muss_json_read_raw_val(s.data, s.len, &p);
        muss_map_str_str_set(&m, k, v);
    }
    return m;
}
static inline MussStr muss_json_get(MussStr s, MussStr key) {
    MussMap_str_str m = muss_json_parse_map(s);
    return muss_map_str_str_get_or(m, key, muss_str_lit("", 0));
}
static inline MussStr muss_json_stringify_map(MussMap_str_str m) {
    MussStr out = muss_str_lit("{", 1);
    bool first = true;
    for (int64_t i = 0; i < m.cap; i++) {
        if (m.states[i] != 1) continue;
        if (!first) out = muss_str_concat(out, muss_str_lit(", ", 2));
        first = false;
        out = muss_str_concat(out, muss_str_lit("\"", 1));
        out = muss_str_concat(out, muss_json_escape(m.keys[i]));
        out = muss_str_concat(out, muss_str_lit("\": \"", 4));
        out = muss_str_concat(out, muss_json_escape(m.vals[i]));
        out = muss_str_concat(out, muss_str_lit("\"", 1));
    }
    return muss_str_concat(out, muss_str_lit("}", 1));
}
static inline MussStr muss_json_stringify_list_int(MussList_i64 l) {
    MussStr out = muss_str_lit("[", 1);
    for (int64_t i = 0; i < l.len; i++) {
        if (i > 0) out = muss_str_concat(out, muss_str_lit(", ", 2));
        out = muss_str_concat(out, muss_i64_to_str(l.data[i]));
    }
    return muss_str_concat(out, muss_str_lit("]", 1));
}
static inline MussStr muss_json_stringify_list_str(MussList_str l) {
    MussStr out = muss_str_lit("[", 1);
    for (int64_t i = 0; i < l.len; i++) {
        if (i > 0) out = muss_str_concat(out, muss_str_lit(", ", 2));
        out = muss_str_concat(out, muss_str_lit("\"", 1));
        out = muss_str_concat(out, muss_json_escape(l.data[i]));
        out = muss_str_concat(out, muss_str_lit("\"", 1));
    }
    return muss_str_concat(out, muss_str_lit("]", 1));
}
"#;
