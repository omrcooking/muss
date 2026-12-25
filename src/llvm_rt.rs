use crate::optimize::OptLevel;
use crate::runtime;
use crate::types::Type;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn runtime_supports_openmp(cc: &str) -> bool {
    let is_clang = cc.to_lowercase().contains("clang") || (cfg!(target_os = "macos") && cc == "cc");
    !(cfg!(target_os = "macos") && is_clang)
}

pub fn find_tool(names: &[&str]) -> Option<String> {
    for &n in names {
        let ok = Command::new(n)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ok {
            return Some(n.to_string());
        }
    }
    None
}

pub fn build_runtime_archive_source() -> String {
    let mut s = String::with_capacity(96 * 1024);
    s.push_str(runtime::MUSS_RUNTIME_HEADER);
    s.push('\n');
    s.push_str(&runtime::emit_list_type(&Type::Int));
    s.push_str(&runtime::emit_list_type(&Type::Float));
    s.push_str(&runtime::emit_list_type(&Type::Bool));
    s.push_str(&runtime::emit_list_type(&Type::Str));
    s.push_str(runtime::MUSS_RUNTIME_STR_SPLIT_AND_SYS);
    s.push_str(runtime::MUSS_RUNTIME_BOOST);
    s.push_str(&runtime::emit_map_type(&Type::Str, &Type::Str));
    s.push_str(runtime::MUSS_RUNTIME_JSON);
    s.push_str(LLVM_RT_WRAPPERS);
    s
}

/// Ensures the cached static native runtime archive (`libmuss_rt_<hash>_<opt>.a`) exists.
/// Uses atomic temp-file compilation + rename so parallel threads/tests never race.
/// Returns `(archive_path, used_openmp)`.
pub fn ensure_runtime_archive(opt_level: OptLevel, cc_override: Option<&str>) -> Result<(PathBuf, bool), String> {
    let cc = match cc_override {
        Some(c) => c.to_string(),
        None => find_tool(&["clang", "gcc", "cc"])
            .ok_or_else(|| "LLVM runtime arşivini oluşturmak için clang veya gcc bulunamadı".to_string())?,
    };
    let ar = find_tool(&["llvm-ar", "ar"])
        .ok_or_else(|| "Statik arşiv oluşturmak için llvm-ar veya ar bulunamadı".to_string())?;

    let is_overboost = opt_level.is_overboost();
    let use_omp = runtime_supports_openmp(&cc);
    let src = build_runtime_archive_source();
    let mut hash_input = src.as_bytes().to_vec();
    hash_input.extend_from_slice(cc.as_bytes());
    hash_input.push(if is_overboost { 1 } else { 0 });
    hash_input.push(if use_omp { 1 } else { 0 });
    let hash = fnv1a_64(&hash_input);
    let opt_tag = if is_overboost { "ob" } else { "std" };

    let cache_dir = std::env::temp_dir().join("muss_rt_cache");
    std::fs::create_dir_all(&cache_dir)
        .map_err(|e| format!("Runtime cache dizini oluşturulamadı: {}", e))?;

    let archive_path = cache_dir.join(format!("libmuss_rt_{:016x}_{}.a", hash, opt_tag));
    if archive_path.exists() && std::fs::metadata(&archive_path).map(|m| m.len() > 0).unwrap_or(false) {
        update_latest_archive(&cache_dir, &archive_path);
        return Ok((archive_path, use_omp));
    }

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let unique = format!("{}_{}", std::process::id(), nanos);
    let c_path = cache_dir.join(format!("muss_rt_{}.c", unique));
    let o_path = cache_dir.join(format!("muss_rt_{}.o", unique));
    let tmp_a_path = cache_dir.join(format!("libmuss_rt_{}.a", unique));

    std::fs::write(&c_path, &src)
        .map_err(|e| format!("Runtime kaynak dosyası yazılamadı: {}", e))?;

    let mut ccmd = Command::new(&cc);
    ccmd.args(["-std=c11", "-O3", "-w", "-c"]);
    if is_overboost {
        ccmd.arg("-DMUSS_OVERBOOST=1");
    }
    if use_omp {
        ccmd.arg("-fopenmp");
    }
    ccmd.arg(&c_path).arg("-o").arg(&o_path);
    let cout = ccmd.output().map_err(|e| format!("Runtime derlenemedi ({}): {}", cc, e))?;
    let _ = std::fs::remove_file(&c_path);
    if !cout.status.success() {
        let _ = std::fs::remove_file(&o_path);
        return Err(format!(
            "LLVM runtime derleme hatası:\n{}",
            String::from_utf8_lossy(&cout.stderr)
        ));
    }

    let aout = Command::new(&ar)
        .args(["rcs"])
        .arg(&tmp_a_path)
        .arg(&o_path)
        .output()
        .map_err(|e| format!("Arşivleyici çalıştırılamadı ({}): {}", ar, e))?;
    let _ = std::fs::remove_file(&o_path);
    if !aout.status.success() {
        let _ = std::fs::remove_file(&tmp_a_path);
        return Err(format!(
            "Runtime arşivleme hatası:\n{}",
            String::from_utf8_lossy(&aout.stderr)
        ));
    }

    // Atomic publish; if another thread/process beat us to it, discard our temp archive.
    if std::fs::rename(&tmp_a_path, &archive_path).is_err() {
        if archive_path.exists() {
            let _ = std::fs::remove_file(&tmp_a_path);
        } else {
            // Cross-device or transient failure fallback: copy then remove
            std::fs::copy(&tmp_a_path, &archive_path)
                .map_err(|e| format!("Runtime arşivi kopyalanamadı: {}", e))?;
            let _ = std::fs::remove_file(&tmp_a_path);
        }
    }

    update_latest_archive(&cache_dir, &archive_path);
    Ok((archive_path, use_omp))
}

fn update_latest_archive(cache_dir: &Path, archive_path: &Path) {
    let latest_path = cache_dir.join("libmuss_rt_latest.a");
    let src_len = std::fs::metadata(archive_path).map(|m| m.len()).unwrap_or(0);
    if src_len == 0 {
        return;
    }
    let same = std::fs::metadata(&latest_path)
        .map(|m| m.len() == src_len)
        .unwrap_or(false)
        && std::fs::read(&latest_path).ok() == std::fs::read(archive_path).ok();
    if same {
        return;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = cache_dir.join(format!("libmuss_rt_latest_{}_{}.tmp", std::process::id(), nanos));
    if std::fs::copy(archive_path, &tmp).is_ok() {
        if std::fs::rename(&tmp, &latest_path).is_err() {
            let _ = std::fs::copy(&tmp, &latest_path);
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

pub fn link_llvm_objects(
    objs: &[PathBuf],
    archive: &Path,
    exe_path: &Path,
    use_omp: bool,
    opt_level: OptLevel,
) -> Result<(), String> {
    let try_link = |linker: &str, use_lld: bool, with_omp: bool| -> Result<(), String> {
        let mut cmd = Command::new(linker);
        if use_lld {
            cmd.arg("-fuse-ld=lld");
        }
        if opt_level.is_overboost() {
            cmd.arg("-O3");
        }
        for o in objs {
            cmd.arg(o);
        }
        cmd.arg(archive);
        if with_omp {
            cmd.arg("-fopenmp");
        }
        cmd.arg("-o").arg(exe_path);
        cmd.args(["-w", "-lm"]);
        let out = cmd
            .output()
            .map_err(|e| format!("Linker '{}' çalıştırılamadı: {}", linker, e))?;
        if !out.status.success() {
            return Err(format!(
                "LLVM link hatası ({}{}):\n{}",
                linker,
                if use_lld { " + lld" } else { "" },
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        Ok(())
    };

    let has_clang = find_tool(&["clang"]).is_some();
    let has_lld = find_tool(&["ld.lld"]).is_some();

    if has_clang && has_lld {
        if try_link("clang", true, use_omp).is_ok() {
            return Ok(());
        }
        // Fallback: clang with default linker (e.g. if lld has OpenMP issue)
        if try_link("clang", false, use_omp).is_ok() {
            return Ok(());
        }
    } else if has_clang {
        if try_link("clang", false, use_omp).is_ok() {
            return Ok(());
        }
    }

    let fallback = if cfg!(target_os = "macos") { "cc" } else { "gcc" };
    try_link(fallback, false, use_omp)
}

const LLVM_RT_WRAPPERS: &str = r#"
/* ============================================================================
 *  Strict Scalar / Pointer-Only ABI Bridge for Native LLVM 19 IR Backend
 *  NO structs > 8 bytes are ever passed or returned by value across this ABI.
 * ============================================================================ */

typedef struct {
    void* data;
    int64_t len;
    int64_t cap;
} MussListRaw;

static inline void muss_rt_zero_str(MussStr* out) {
    out->data = "";
    out->len = 0;
}

static inline MussList_i64 muss_raw_to_li64(const MussListRaw* r) {
    MussList_i64 l; l.data = (int64_t*)r->data; l.len = r->len; l.cap = r->cap; return l;
}
static inline void muss_li64_to_raw(MussList_i64 l, MussListRaw* out) {
    out->data = l.data; out->len = l.len; out->cap = l.cap;
}
static inline MussList_f64 muss_raw_to_lf64(const MussListRaw* r) {
    MussList_f64 l; l.data = (double*)r->data; l.len = r->len; l.cap = r->cap; return l;
}
static inline void muss_lf64_to_raw(MussList_f64 l, MussListRaw* out) {
    out->data = l.data; out->len = l.len; out->cap = l.cap;
}
static inline MussList_bool muss_raw_to_lbool(const MussListRaw* r) {
    MussList_bool l; l.data = (bool*)r->data; l.len = r->len; l.cap = r->cap; return l;
}
static inline MussList_str muss_raw_to_lstr(const MussListRaw* r) {
    MussList_str l; l.data = (MussStr*)r->data; l.len = r->len; l.cap = r->cap; return l;
}
static inline void muss_lstr_to_raw(MussList_str l, MussListRaw* out) {
    out->data = l.data; out->len = l.len; out->cap = l.cap;
}

/* ============ Init / Panic / Assert / IO ============ */
void muss_rt_init(int32_t argc, char** argv) {
    muss_g_argc = argc;
    muss_g_argv = argv;
#ifdef _WIN32
    setvbuf(stdout, NULL, _IONBF, 0);
#endif
}

void muss_rt_panic(const MussStr* msg) {
    fprintf(stderr, "Muss panic: %.*s\n", (int)msg->len, msg->data);
    exit(1);
}

void muss_rt_assert(int8_t cond, const MussStr* msg) {
    if (!cond) {
        fprintf(stderr, "Muss assert failed: %.*s\n", (int)msg->len, msg->data);
        exit(1);
    }
}

void muss_rt_print_i64(int64_t v) { fprintf(stdout, "%lld", (long long)v); }
void muss_rt_print_f64(double v) { fprintf(stdout, "%.6g", v); }
void muss_rt_print_bool(int8_t v) { fputs(v ? "true" : "false", stdout); }
void muss_rt_print_str(const MussStr* s) { fwrite(s->data, 1, (size_t)s->len, stdout); }
void muss_rt_print_space(void) { fputc(' ', stdout); }
void muss_rt_print_nl(void) { fputc('\n', stdout); }

void muss_rt_eprint_i64(int64_t v) { fprintf(stderr, "%lld", (long long)v); }
void muss_rt_eprint_f64(double v) { fprintf(stderr, "%.6g", v); }
void muss_rt_eprint_bool(int8_t v) { fputs(v ? "true" : "false", stderr); }
void muss_rt_eprint_str(const MussStr* s) { fwrite(s->data, 1, (size_t)s->len, stderr); }
void muss_rt_eprint_space(void) { fputc(' ', stderr); }
void muss_rt_eprint_nl(void) { fputc('\n', stderr); }

void muss_rt_input(const MussStr* prompt, MussStr* out) {
    if (prompt && prompt->len > 0) {
        fwrite(prompt->data, 1, (size_t)prompt->len, stdout);
        fflush(stdout);
    }
    *out = muss_io_read_line();
}

/* ============ Exception Handling (portable C setjmp) ============ */
int64_t muss_rt_try_call(void (*fn)(void*), void* ctx) {
    volatile int prev_depth = muss_exc.depth;
    if (prev_depth >= MUSS_MAX_TRY_DEPTH) {
        fprintf(stderr, "Muss panic: try nesting limit exceeded\n");
        exit(1);
    }
    muss_exc.depth = prev_depth + 1;
    if (setjmp(muss_exc.frames[prev_depth]) == 0) {
        fn(ctx);
        muss_exc.depth = prev_depth;
        return 0;
    } else {
        muss_exc.depth = prev_depth;
        return 1;
    }
}

void muss_rt_raise(const MussStr* msg) {
    muss_raise(*msg);
}

void muss_rt_last_err(MussStr* out) {
    *out = muss_exc.msg;
}

/* ============ Parallel Loop Runner (OpenMP or Sequential Fallback) ============ */
int64_t muss_rt_parallel_for(
    int64_t start,
    int64_t end,
    int64_t dynamic,
    void (*body)(int64_t tid, int64_t lo, int64_t hi, void* ctx),
    void* ctx
) {
    int64_t total = end - start;
    if (total <= 0) return 1;
#ifdef _OPENMP
    int64_t actual_threads = 1;
    if (dynamic) {
        int64_t next_idx = start;
        #pragma omp parallel
        {
            int tid = omp_get_thread_num();
            int nt = omp_get_num_threads();
            if (tid == 0) actual_threads = (nt > 64) ? 64 : nt;
            if (tid < 64) {
                for (;;) {
                    int64_t lo;
                    #pragma omp atomic capture
                    { lo = next_idx; next_idx += 64; }
                    if (lo >= end) break;
                    int64_t hi = lo + 64;
                    if (hi > end) hi = end;
                    body((int64_t)tid, lo, hi, ctx);
                }
            }
        }
    } else {
        #pragma omp parallel
        {
            int tid = omp_get_thread_num();
            int nt = omp_get_num_threads();
            if (nt > 64) nt = 64;
            if (tid == 0) actual_threads = nt;
            if (tid < 64) {
                int64_t chunk = (total + nt - 1) / nt;
                int64_t lo = start + (int64_t)tid * chunk;
                int64_t hi = lo + chunk;
                if (hi > end) hi = end;
                if (lo < end) body((int64_t)tid, lo, hi, ctx);
            }
        }
    }
    return actual_threads;
#else
    (void)dynamic;
    body(0, start, end, ctx);
    return 1;
#endif
}

/* ============ Strings / Conversions / Arithmetic ============ */
void muss_rt_str_copy(const MussStr* src, MussStr* out) {
    *out = muss_str_copy_len(src->data, src->len);
}
void muss_rt_str_concat(const MussStr* a, const MussStr* b, MussStr* out) {
    *out = muss_str_concat(*a, *b);
}
int8_t muss_rt_str_eq(const MussStr* a, const MussStr* b) {
    return muss_str_eq(*a, *b) ? 1 : 0;
}
int64_t muss_rt_str_cmp(const MussStr* a, const MussStr* b) {
    return (int64_t)muss_str_cmp(*a, *b);
}
void muss_rt_str_char_at(const MussStr* s, int64_t idx, MussStr* out) {
    *out = muss_str_index(*s, idx);
}
void muss_rt_str_slice(const MussStr* s, int64_t start, int64_t end, MussStr* out) {
    *out = muss_str_slice(*s, start, end);
}
void muss_rt_str_upper(const MussStr* s, MussStr* out) { *out = muss_str_upper(*s); }
void muss_rt_str_lower(const MussStr* s, MussStr* out) { *out = muss_str_lower(*s); }
void muss_rt_str_trim(const MussStr* s, MussStr* out) { *out = muss_str_trim(*s); }
void muss_rt_str_reverse(const MussStr* s, MussStr* out) { *out = muss_str_reverse(*s); }
void muss_rt_str_replace(const MussStr* s, const MussStr* from, const MussStr* to, MussStr* out) {
    *out = muss_str_replace(*s, *from, *to);
}
void muss_rt_str_repeat(const MussStr* s, int64_t times, MussStr* out) {
    *out = muss_str_repeat(*s, times);
}
int8_t muss_rt_str_contains(const MussStr* s, const MussStr* sub) {
    return muss_str_contains(*s, *sub) ? 1 : 0;
}
int8_t muss_rt_str_starts_with(const MussStr* s, const MussStr* p) {
    return muss_str_starts_with(*s, *p) ? 1 : 0;
}
int8_t muss_rt_str_ends_with(const MussStr* s, const MussStr* suf) {
    return muss_str_ends_with(*s, *suf) ? 1 : 0;
}
int64_t muss_rt_str_index_of(const MussStr* s, const MussStr* sub) {
    return muss_str_index_of(*s, *sub);
}
int64_t muss_rt_str_len(const MussStr* s) { return s->len; }
void muss_rt_str_split(const MussStr* s, const MussStr* sep, MussListRaw* out) {
    muss_lstr_to_raw(muss_str_split(*s, *sep), out);
}
void muss_rt_str_join(const MussStr* sep, const MussListRaw* l, MussStr* out) {
    *out = muss_str_join(*sep, muss_raw_to_lstr(l));
}

void muss_rt_i64_to_str(int64_t v, MussStr* out) { *out = muss_i64_to_str(v); }
void muss_rt_f64_to_str(double v, MussStr* out) { *out = muss_f64_to_str(v); }
void muss_rt_bool_to_str(int8_t v, MussStr* out) { *out = muss_bool_to_str(v != 0); }
int64_t muss_rt_str_to_i64(const MussStr* s) { return muss_str_to_i64(*s); }
double muss_rt_str_to_f64(const MussStr* s) { return muss_str_to_f64(*s); }
void muss_rt_chr(int64_t c, MussStr* out) { *out = muss_chr(c); }
int64_t muss_rt_ord(const MussStr* s) { return muss_ord(*s); }
void muss_rt_hex(int64_t n, MussStr* out) { *out = muss_hex(n); }
void muss_rt_bin(int64_t n, MussStr* out) { *out = muss_bin(n); }

int64_t muss_rt_pow_i64(int64_t b, int64_t e) { return muss_ipow(b, e); }
int64_t muss_rt_floordiv_i64(int64_t a, int64_t b) { return muss_floordiv(a, b); }
int64_t muss_rt_mod_i64(int64_t a, int64_t b) { return muss_imod(a, b); }

/* ============ Generic MussListRaw ============ */
void muss_rt_list_new(MussListRaw* out, int64_t elem_size, int64_t cap) {
    if (cap < 4) cap = 4;
    if (elem_size < 1) elem_size = 1;
    out->data = malloc((size_t)cap * (size_t)elem_size);
    out->len = 0;
    out->cap = cap;
}

void muss_rt_list_reserve(MussListRaw* l, int64_t elem_size, int64_t needed) {
    if (needed <= l->cap) return;
    int64_t ncap = l->cap > 0 ? l->cap : 4;
    while (ncap < needed) ncap *= 2;
    l->data = realloc(l->data, (size_t)ncap * (size_t)elem_size);
    l->cap = ncap;
}

void muss_rt_list_push_bytes(MussListRaw* l, int64_t elem_size, const void* elem) {
    if (l->len >= l->cap) {
        muss_rt_list_reserve(l, elem_size, l->len + 1);
    }
    memcpy((uint8_t*)l->data + (size_t)l->len * (size_t)elem_size, elem, (size_t)elem_size);
    l->len++;
}

int64_t muss_rt_list_norm_idx(const MussListRaw* l, int64_t idx) {
    if (idx < 0) idx += l->len;
    MUSS_BOUNDS_CHECK(idx, l->len);
    return idx;
}

void muss_rt_list_slice(const MussListRaw* l, int64_t elem_size, int64_t start, int64_t end, MussListRaw* out) {
    if (start < 0) start += l->len;
    if (end < 0) end += l->len;
    if (start < 0) start = 0;
    if (end > l->len) end = l->len;
    if (end < start) end = start;
    int64_t n = end - start;
    muss_rt_list_new(out, elem_size, n > 0 ? n : 4);
    if (n > 0) {
        memcpy(out->data, (const uint8_t*)l->data + (size_t)start * (size_t)elem_size, (size_t)n * (size_t)elem_size);
        out->len = n;
    }
}

void muss_rt_list_reverse(MussListRaw* l, int64_t elem_size) {
    if (l->len <= 1) return;
    uint8_t tmp_stack[64];
    uint8_t* tmp = (elem_size <= 64) ? tmp_stack : (uint8_t*)malloc((size_t)elem_size);
    uint8_t* base = (uint8_t*)l->data;
    for (int64_t i = 0; i < l->len / 2; i++) {
        uint8_t* a = base + (size_t)i * (size_t)elem_size;
        uint8_t* b = base + (size_t)(l->len - 1 - i) * (size_t)elem_size;
        memcpy(tmp, a, (size_t)elem_size);
        memcpy(a, b, (size_t)elem_size);
        memcpy(b, tmp, (size_t)elem_size);
    }
    if (elem_size > 64) free(tmp);
}

void muss_rt_list_reversed(const MussListRaw* l, int64_t elem_size, MussListRaw* out) {
    muss_rt_list_slice(l, elem_size, 0, l->len, out);
    muss_rt_list_reverse(out, elem_size);
}

void muss_rt_list_sort_i64(MussListRaw* l) {
    MussList_i64 tmp = muss_raw_to_li64(l);
    muss_list_i64_sort(&tmp);
}
void muss_rt_list_sorted_i64(const MussListRaw* l, MussListRaw* out) {
    muss_rt_list_slice(l, 8, 0, l->len, out);
    muss_rt_list_sort_i64(out);
}
void muss_rt_list_sort_f64(MussListRaw* l) {
    MussList_f64 tmp = muss_raw_to_lf64(l);
    muss_list_f64_sort(&tmp);
}
void muss_rt_list_sorted_f64(const MussListRaw* l, MussListRaw* out) {
    muss_rt_list_slice(l, 8, 0, l->len, out);
    muss_rt_list_sort_f64(out);
}
void muss_rt_list_sort_str(MussListRaw* l) {
    MussList_str tmp = muss_raw_to_lstr(l);
    muss_list_str_sort(&tmp);
}
void muss_rt_list_sorted_str(const MussListRaw* l, MussListRaw* out) {
    muss_rt_list_slice(l, (int64_t)sizeof(MussStr), 0, l->len, out);
    muss_rt_list_sort_str(out);
}

int8_t muss_rt_list_contains_bytes(const MussListRaw* l, int64_t elem_size, const void* elem) {
    const uint8_t* base = (const uint8_t*)l->data;
    for (int64_t i = 0; i < l->len; i++) {
        if (memcmp(base + (size_t)i * (size_t)elem_size, elem, (size_t)elem_size) == 0) return 1;
    }
    return 0;
}

int8_t muss_rt_list_contains_str(const MussListRaw* l, const MussStr* elem) {
    const MussStr* arr = (const MussStr*)l->data;
    for (int64_t i = 0; i < l->len; i++) {
        if (muss_str_eq(arr[i], *elem)) return 1;
    }
    return 0;
}

void muss_rt_list_format_i64(const MussListRaw* l, MussStr* out) {
    MussStr acc = muss_str_lit("[", 1);
    const int64_t* arr = (const int64_t*)l->data;
    for (int64_t i = 0; i < l->len; i++) {
        if (i > 0) acc = muss_str_concat(acc, muss_str_lit(", ", 2));
        acc = muss_str_concat(acc, muss_i64_to_str(arr[i]));
    }
    *out = muss_str_concat(acc, muss_str_lit("]", 1));
}
void muss_rt_list_format_f64(const MussListRaw* l, MussStr* out) {
    MussStr acc = muss_str_lit("[", 1);
    const double* arr = (const double*)l->data;
    for (int64_t i = 0; i < l->len; i++) {
        if (i > 0) acc = muss_str_concat(acc, muss_str_lit(", ", 2));
        acc = muss_str_concat(acc, muss_f64_to_str(arr[i]));
    }
    *out = muss_str_concat(acc, muss_str_lit("]", 1));
}
void muss_rt_list_format_bool(const MussListRaw* l, MussStr* out) {
    MussStr acc = muss_str_lit("[", 1);
    const uint8_t* arr = (const uint8_t*)l->data;
    for (int64_t i = 0; i < l->len; i++) {
        if (i > 0) acc = muss_str_concat(acc, muss_str_lit(", ", 2));
        acc = muss_str_concat(acc, muss_bool_to_str(arr[i] != 0));
    }
    *out = muss_str_concat(acc, muss_str_lit("]", 1));
}
void muss_rt_list_format_str(const MussListRaw* l, MussStr* out) {
    MussStr acc = muss_str_lit("[", 1);
    const MussStr* arr = (const MussStr*)l->data;
    for (int64_t i = 0; i < l->len; i++) {
        if (i > 0) acc = muss_str_concat(acc, muss_str_lit(", ", 2));
        acc = muss_str_concat(acc, muss_str_lit("\"", 1));
        acc = muss_str_concat(acc, arr[i]);
        acc = muss_str_concat(acc, muss_str_lit("\"", 1));
    }
    *out = muss_str_concat(acc, muss_str_lit("]", 1));
}

/* ============ Generic Hash Helpers ============ */
/* key_kind: 0=i64, 1=f64, 2=bool(i8), 3=MussStr, 4=raw_bytes */
static inline uint64_t muss_dyn_hash(int32_t kind, const void* ptr, int64_t sz) {
    if (kind == 0) return muss_hash_i64(*(const int64_t*)ptr);
    if (kind == 1) return muss_hash_f64(*(const double*)ptr);
    if (kind == 2) return muss_hash_bool(*(const uint8_t*)ptr != 0);
    if (kind == 3) return muss_hash_str(*(const MussStr*)ptr);
    const uint8_t* b = (const uint8_t*)ptr;
    uint64_t h = 0xcbf29ce484222325ULL;
    for (int64_t i = 0; i < sz; i++) { h ^= b[i]; h *= 0x100000001b3ULL; }
    return h;
}
static inline bool muss_dyn_eq(int32_t kind, const void* a, const void* b, int64_t sz) {
    if (kind == 0) return *(const int64_t*)a == *(const int64_t*)b;
    if (kind == 1) return *(const double*)a == *(const double*)b;
    if (kind == 2) return (*(const uint8_t*)a != 0) == (*(const uint8_t*)b != 0);
    if (kind == 3) return muss_str_eq(*(const MussStr*)a, *(const MussStr*)b);
    return memcmp(a, b, (size_t)sz) == 0;
}

/* ============ Generic MussDynMap ============ */
typedef struct {
    int32_t key_kind;
    int64_t key_size;
    int64_t val_size;
    int64_t len;
    int64_t cap;
    uint8_t* keys;
    uint8_t* vals;
    uint8_t* states; /* 0=empty, 1=used, 2=tombstone */
} MussDynMap;

void* muss_rt_map_new(int32_t key_kind, int64_t key_size, int64_t val_size, int64_t cap) {
    MussDynMap* m = (MussDynMap*)malloc(sizeof(MussDynMap));
    int64_t c = 16;
    while (c < cap * 2) c *= 2;
    m->key_kind = key_kind;
    m->key_size = key_size > 0 ? key_size : 1;
    m->val_size = val_size > 0 ? val_size : 1;
    m->len = 0;
    m->cap = c;
    m->keys = (uint8_t*)calloc((size_t)c, (size_t)m->key_size);
    m->vals = (uint8_t*)calloc((size_t)c, (size_t)m->val_size);
    m->states = (uint8_t*)calloc((size_t)c, 1);
    return m;
}

void muss_rt_map_set(void* mp, const void* key, const void* val);

static void muss_dyn_map_grow(MussDynMap* m) {
    int64_t old_cap = m->cap;
    uint8_t* old_keys = m->keys;
    uint8_t* old_vals = m->vals;
    uint8_t* old_states = m->states;
    int64_t nc = old_cap * 2;
    m->cap = nc;
    m->len = 0;
    m->keys = (uint8_t*)calloc((size_t)nc, (size_t)m->key_size);
    m->vals = (uint8_t*)calloc((size_t)nc, (size_t)m->val_size);
    m->states = (uint8_t*)calloc((size_t)nc, 1);
    for (int64_t i = 0; i < old_cap; i++) {
        if (old_states[i] == 1) {
            muss_rt_map_set(m, old_keys + (size_t)i * (size_t)m->key_size, old_vals + (size_t)i * (size_t)m->val_size);
        }
    }
    free(old_keys); free(old_vals); free(old_states);
}

void muss_rt_map_set(void* mp, const void* key, const void* val) {
    MussDynMap* m = (MussDynMap*)mp;
    if ((m->len + 1) * 100 >= m->cap * 65) muss_dyn_map_grow(m);
    uint64_t mask = (uint64_t)(m->cap - 1);
    uint64_t idx = muss_dyn_hash(m->key_kind, key, m->key_size) & mask;
    int64_t ft = -1;
    while (m->states[idx] != 0) {
        if (m->states[idx] == 1 && muss_dyn_eq(m->key_kind, m->keys + (size_t)idx * (size_t)m->key_size, key, m->key_size)) {
            memcpy(m->vals + (size_t)idx * (size_t)m->val_size, val, (size_t)m->val_size);
            return;
        }
        if (m->states[idx] == 2 && ft < 0) ft = (int64_t)idx;
        idx = (idx + 1) & mask;
    }
    if (ft >= 0) idx = (uint64_t)ft;
    memcpy(m->keys + (size_t)idx * (size_t)m->key_size, key, (size_t)m->key_size);
    memcpy(m->vals + (size_t)idx * (size_t)m->val_size, val, (size_t)m->val_size);
    m->states[idx] = 1;
    m->len++;
}

void* muss_rt_map_get_ptr(void* mp, const void* key) {
    MussDynMap* m = (MussDynMap*)mp;
    uint64_t mask = (uint64_t)(m->cap - 1);
    uint64_t idx = muss_dyn_hash(m->key_kind, key, m->key_size) & mask;
    while (m->states[idx] != 0) {
        if (m->states[idx] == 1 && muss_dyn_eq(m->key_kind, m->keys + (size_t)idx * (size_t)m->key_size, key, m->key_size)) {
            return m->vals + (size_t)idx * (size_t)m->val_size;
        }
        idx = (idx + 1) & mask;
    }
    return NULL;
}

int8_t muss_rt_map_try_get(void* mp, const void* key, void* out_val) {
    void* p = muss_rt_map_get_ptr(mp, key);
    if (!p) return 0;
    memcpy(out_val, p, (size_t)((MussDynMap*)mp)->val_size);
    return 1;
}

int8_t muss_rt_map_has(void* mp, const void* key) {
    return muss_rt_map_get_ptr(mp, key) != NULL ? 1 : 0;
}

void muss_rt_map_remove(void* mp, const void* key) {
    MussDynMap* m = (MussDynMap*)mp;
    uint64_t mask = (uint64_t)(m->cap - 1);
    uint64_t idx = muss_dyn_hash(m->key_kind, key, m->key_size) & mask;
    while (m->states[idx] != 0) {
        if (m->states[idx] == 1 && muss_dyn_eq(m->key_kind, m->keys + (size_t)idx * (size_t)m->key_size, key, m->key_size)) {
            m->states[idx] = 2;
            m->len--;
            return;
        }
        idx = (idx + 1) & mask;
    }
}

int64_t muss_rt_map_len(void* mp) { return ((MussDynMap*)mp)->len; }
int64_t muss_rt_map_cap(void* mp) { return ((MussDynMap*)mp)->cap; }
int8_t muss_rt_map_slot_used(void* mp, int64_t i) { return ((MussDynMap*)mp)->states[i] == 1 ? 1 : 0; }
void* muss_rt_map_slot_key(void* mp, int64_t i) {
    MussDynMap* m = (MussDynMap*)mp;
    return m->keys + (size_t)i * (size_t)m->key_size;
}
void* muss_rt_map_slot_val(void* mp, int64_t i) {
    MussDynMap* m = (MussDynMap*)mp;
    return m->vals + (size_t)i * (size_t)m->val_size;
}
void muss_rt_map_clear(void* mp) {
    MussDynMap* m = (MussDynMap*)mp;
    memset(m->states, 0, (size_t)m->cap);
    m->len = 0;
}
void muss_rt_map_keys(void* mp, MussListRaw* out) {
    MussDynMap* m = (MussDynMap*)mp;
    muss_rt_list_new(out, m->key_size, m->len > 0 ? m->len : 4);
    for (int64_t i = 0; i < m->cap; i++) {
        if (m->states[i] == 1) muss_rt_list_push_bytes(out, m->key_size, m->keys + (size_t)i * (size_t)m->key_size);
    }
}
void muss_rt_map_values(void* mp, MussListRaw* out) {
    MussDynMap* m = (MussDynMap*)mp;
    muss_rt_list_new(out, m->val_size, m->len > 0 ? m->len : 4);
    for (int64_t i = 0; i < m->cap; i++) {
        if (m->states[i] == 1) muss_rt_list_push_bytes(out, m->val_size, m->vals + (size_t)i * (size_t)m->val_size);
    }
}

/* ============ Generic MussDynSet ============ */
typedef struct {
    int32_t elem_kind;
    int64_t elem_size;
    int64_t len;
    int64_t cap;
    uint8_t* items;
    uint8_t* states;
} MussDynSet;

void* muss_rt_set_new(int32_t elem_kind, int64_t elem_size, int64_t cap) {
    MussDynSet* s = (MussDynSet*)malloc(sizeof(MussDynSet));
    int64_t c = 16;
    while (c < cap * 2) c *= 2;
    s->elem_kind = elem_kind;
    s->elem_size = elem_size > 0 ? elem_size : 1;
    s->len = 0;
    s->cap = c;
    s->items = (uint8_t*)calloc((size_t)c, (size_t)s->elem_size);
    s->states = (uint8_t*)calloc((size_t)c, 1);
    return s;
}

void muss_rt_set_add(void* sp, const void* elem);

static void muss_dyn_set_grow(MussDynSet* s) {
    int64_t old_cap = s->cap;
    uint8_t* old_items = s->items;
    uint8_t* old_states = s->states;
    int64_t nc = old_cap * 2;
    s->cap = nc;
    s->len = 0;
    s->items = (uint8_t*)calloc((size_t)nc, (size_t)s->elem_size);
    s->states = (uint8_t*)calloc((size_t)nc, 1);
    for (int64_t i = 0; i < old_cap; i++) {
        if (old_states[i] == 1) muss_rt_set_add(s, old_items + (size_t)i * (size_t)s->elem_size);
    }
    free(old_items); free(old_states);
}

void muss_rt_set_add(void* sp, const void* elem) {
    MussDynSet* s = (MussDynSet*)sp;
    if ((s->len + 1) * 100 >= s->cap * 65) muss_dyn_set_grow(s);
    uint64_t mask = (uint64_t)(s->cap - 1);
    uint64_t idx = muss_dyn_hash(s->elem_kind, elem, s->elem_size) & mask;
    int64_t ft = -1;
    while (s->states[idx] != 0) {
        if (s->states[idx] == 1 && muss_dyn_eq(s->elem_kind, s->items + (size_t)idx * (size_t)s->elem_size, elem, s->elem_size)) return;
        if (s->states[idx] == 2 && ft < 0) ft = (int64_t)idx;
        idx = (idx + 1) & mask;
    }
    if (ft >= 0) idx = (uint64_t)ft;
    memcpy(s->items + (size_t)idx * (size_t)s->elem_size, elem, (size_t)s->elem_size);
    s->states[idx] = 1;
    s->len++;
}

int8_t muss_rt_set_has(void* sp, const void* elem) {
    MussDynSet* s = (MussDynSet*)sp;
    uint64_t mask = (uint64_t)(s->cap - 1);
    uint64_t idx = muss_dyn_hash(s->elem_kind, elem, s->elem_size) & mask;
    while (s->states[idx] != 0) {
        if (s->states[idx] == 1 && muss_dyn_eq(s->elem_kind, s->items + (size_t)idx * (size_t)s->elem_size, elem, s->elem_size)) return 1;
        idx = (idx + 1) & mask;
    }
    return 0;
}

void muss_rt_set_remove(void* sp, const void* elem) {
    MussDynSet* s = (MussDynSet*)sp;
    uint64_t mask = (uint64_t)(s->cap - 1);
    uint64_t idx = muss_dyn_hash(s->elem_kind, elem, s->elem_size) & mask;
    while (s->states[idx] != 0) {
        if (s->states[idx] == 1 && muss_dyn_eq(s->elem_kind, s->items + (size_t)idx * (size_t)s->elem_size, elem, s->elem_size)) {
            s->states[idx] = 2; s->len--; return;
        }
        idx = (idx + 1) & mask;
    }
}

int64_t muss_rt_set_len(void* sp) { return ((MussDynSet*)sp)->len; }
int64_t muss_rt_set_cap(void* sp) { return ((MussDynSet*)sp)->cap; }
int8_t muss_rt_set_slot_used(void* sp, int64_t i) { return ((MussDynSet*)sp)->states[i] == 1 ? 1 : 0; }
void* muss_rt_set_slot_elem(void* sp, int64_t i) {
    MussDynSet* s = (MussDynSet*)sp;
    return s->items + (size_t)i * (size_t)s->elem_size;
}
void muss_rt_set_clear(void* sp) {
    MussDynSet* s = (MussDynSet*)sp;
    memset(s->states, 0, (size_t)s->cap);
    s->len = 0;
}
void muss_rt_set_to_list(void* sp, MussListRaw* out) {
    MussDynSet* s = (MussDynSet*)sp;
    muss_rt_list_new(out, s->elem_size, s->len > 0 ? s->len : 4);
    for (int64_t i = 0; i < s->cap; i++) {
        if (s->states[i] == 1) muss_rt_list_push_bytes(out, s->elem_size, s->items + (size_t)i * (size_t)s->elem_size);
    }
}
void* muss_rt_set_union(void* ap, void* bp) {
    MussDynSet* a = (MussDynSet*)ap;
    MussDynSet* b = (MussDynSet*)bp;
    MussDynSet* out = (MussDynSet*)muss_rt_set_new(a->elem_kind, a->elem_size, a->len + b->len + 4);
    for (int64_t i = 0; i < a->cap; i++) if (a->states[i] == 1) muss_rt_set_add(out, a->items + (size_t)i * (size_t)a->elem_size);
    for (int64_t i = 0; i < b->cap; i++) if (b->states[i] == 1) muss_rt_set_add(out, b->items + (size_t)i * (size_t)b->elem_size);
    return out;
}
void* muss_rt_set_intersect(void* ap, void* bp) {
    MussDynSet* a = (MussDynSet*)ap;
    MussDynSet* b = (MussDynSet*)bp;
    MussDynSet* out = (MussDynSet*)muss_rt_set_new(a->elem_kind, a->elem_size, a->len + 4);
    for (int64_t i = 0; i < a->cap; i++) {
        if (a->states[i] == 1) {
            void* el = a->items + (size_t)i * (size_t)a->elem_size;
            if (muss_rt_set_has(b, el)) muss_rt_set_add(out, el);
        }
    }
    return out;
}

/* ============ stdlib: math ============ */
double muss_rt_math_clamp(double x, double lo, double hi) { return muss_math_clamp(x, lo, hi); }
double muss_rt_math_lerp(double a, double b, double t) { return muss_math_lerp(a, b, t); }
double muss_rt_math_degrees(double r) { return muss_math_degrees(r); }
double muss_rt_math_radians(double d) { return muss_math_radians(d); }
double muss_rt_math_sign(double x) { return muss_math_sign(x); }
int8_t muss_rt_math_is_nan(double x) { return muss_math_is_nan(x) ? 1 : 0; }
int8_t muss_rt_math_is_inf(double x) { return muss_math_is_inf(x) ? 1 : 0; }
int64_t muss_rt_math_gcd(int64_t a, int64_t b) { return muss_math_gcd(a, b); }
int64_t muss_rt_math_lcm(int64_t a, int64_t b) { return muss_math_lcm(a, b); }
int8_t muss_rt_math_is_prime(int64_t n) { return muss_math_is_prime(n) ? 1 : 0; }

/* ============ stdlib: io ============ */
void muss_rt_io_read_line(MussStr* out) { *out = muss_io_read_line(); }
void muss_rt_io_write(const MussStr* s) { muss_io_write(*s); }
void muss_rt_io_writeln(const MussStr* s) { muss_io_writeln(*s); }
void muss_rt_io_eprintln(const MussStr* s) { muss_io_eprintln(*s); }
void muss_rt_io_flush(void) { muss_io_flush(); }

/* ============ stdlib: fs ============ */
void muss_rt_fs_read_file(const MussStr* p, MussStr* out) { *out = muss_fs_read_file(*p); }
int8_t muss_rt_fs_write_file(const MussStr* p, const MussStr* c) { return muss_fs_write_file(*p, *c) ? 1 : 0; }
int8_t muss_rt_fs_append_file(const MussStr* p, const MussStr* c) { return muss_fs_append_file(*p, *c) ? 1 : 0; }
int8_t muss_rt_fs_exists(const MussStr* p) { return muss_fs_exists(*p) ? 1 : 0; }
int8_t muss_rt_fs_is_file(const MussStr* p) { return muss_fs_is_file(*p) ? 1 : 0; }
int8_t muss_rt_fs_remove_file(const MussStr* p) { return muss_fs_remove_file(*p) ? 1 : 0; }
void muss_rt_fs_list_dir(const MussStr* p, MussListRaw* out) { muss_lstr_to_raw(muss_fs_list_dir(*p), out); }
int8_t muss_rt_fs_mkdir(const MussStr* p) { return muss_fs_mkdir(*p) ? 1 : 0; }
int8_t muss_rt_fs_mkdir_all(const MussStr* p) { return muss_fs_mkdir_all(*p) ? 1 : 0; }
int8_t muss_rt_fs_rmdir(const MussStr* p) { return muss_fs_rmdir(*p) ? 1 : 0; }
int8_t muss_rt_fs_rename(const MussStr* s, const MussStr* d) { return muss_fs_rename(*s, *d) ? 1 : 0; }
int8_t muss_rt_fs_is_dir(const MussStr* p) { return muss_fs_is_dir(*p) ? 1 : 0; }
int64_t muss_rt_fs_file_size(const MussStr* p) { return muss_fs_file_size(*p); }
int8_t muss_rt_fs_copy_file(const MussStr* s, const MussStr* d) { return muss_fs_copy_file(*s, *d) ? 1 : 0; }
void muss_rt_fs_read_lines(const MussStr* p, MussListRaw* out) { muss_lstr_to_raw(muss_fs_read_lines(*p), out); }
int8_t muss_rt_fs_write_lines(const MussStr* p, const MussListRaw* lines) { return muss_fs_write_lines(*p, muss_raw_to_lstr(lines)) ? 1 : 0; }

/* ============ stdlib: path ============ */
void muss_rt_path_join(const MussStr* a, const MussStr* b, MussStr* out) { *out = muss_path_join(*a, *b); }
void muss_rt_path_basename(const MussStr* p, MussStr* out) { *out = muss_path_basename(*p); }
void muss_rt_path_dirname(const MussStr* p, MussStr* out) { *out = muss_path_dirname(*p); }
void muss_rt_path_ext(const MussStr* p, MussStr* out) { *out = muss_path_ext(*p); }
void muss_rt_path_stem(const MussStr* p, MussStr* out) { *out = muss_path_stem(*p); }
int8_t muss_rt_path_is_abs(const MussStr* p) { return muss_path_is_abs(*p) ? 1 : 0; }
void muss_rt_path_normalize(const MussStr* p, MussStr* out) { *out = muss_path_normalize(*p); }
void muss_rt_path_to_posix(const MussStr* p, MussStr* out) { *out = muss_path_to_posix(*p); }
void muss_rt_path_with_ext(const MussStr* p, const MussStr* ext, MussStr* out) { *out = muss_path_with_ext(*p, *ext); }

/* ============ stdlib: os & sys ============ */
void muss_rt_os_name(MussStr* out) { *out = muss_os_name(); }
void muss_rt_os_arch(MussStr* out) { *out = muss_os_arch(); }
int8_t muss_rt_os_is_windows(void) { return muss_os_is_windows() ? 1 : 0; }
int8_t muss_rt_os_is_macos(void) { return muss_os_is_macos() ? 1 : 0; }
int8_t muss_rt_os_is_linux(void) { return muss_os_is_linux() ? 1 : 0; }
int8_t muss_rt_os_is_unix(void) { return muss_os_is_unix() ? 1 : 0; }
void muss_rt_os_path_sep(MussStr* out) { *out = muss_os_path_sep(); }
void muss_rt_os_line_ending(MussStr* out) { *out = muss_os_line_ending(); }
int64_t muss_rt_os_pid(void) { return muss_os_pid(); }
int64_t muss_rt_os_cpu_count(void) { return muss_os_cpu_count(); }
void muss_rt_os_cwd(MussStr* out) { *out = muss_os_cwd(); }
int8_t muss_rt_os_chdir(const MussStr* p) { return muss_os_chdir(*p) ? 1 : 0; }
void muss_rt_os_home_dir(MussStr* out) { *out = muss_os_home_dir(); }
void muss_rt_os_temp_dir(MussStr* out) { *out = muss_os_temp_dir(); }
void muss_rt_os_env(const MussStr* k, MussStr* out) { *out = muss_os_env(*k); }
void muss_rt_os_env_or(const MussStr* k, const MussStr* d, MussStr* out) { *out = muss_os_env_or(*k, *d); }
int8_t muss_rt_os_set_env(const MussStr* k, const MussStr* v) { return muss_os_set_env(*k, *v) ? 1 : 0; }
int64_t muss_rt_os_exec(const MussStr* cmd) { return muss_os_exec(*cmd); }
void muss_rt_os_exec_output(const MussStr* cmd, MussStr* out) { *out = muss_os_exec_output(*cmd); }
void muss_rt_os_exit(int64_t code) { muss_os_exit(code); }
void muss_rt_sys_args(MussListRaw* out) { muss_lstr_to_raw(muss_sys_args(), out); }

/* ============ stdlib: crypto ============ */
void muss_rt_crypto_sha256(const MussStr* s, MussStr* out) { *out = muss_crypto_sha256(*s); }
int64_t muss_rt_crypto_crc32(const MussStr* s) { return muss_crypto_crc32(*s); }
int64_t muss_rt_crypto_fnv1a(const MussStr* s) { return muss_crypto_fnv1a(*s); }
void muss_rt_crypto_uuid4(MussStr* out) { *out = muss_crypto_uuid4(); }
void muss_rt_crypto_random_hex(int64_t n, MussStr* out) { *out = muss_crypto_random_hex(n); }

/* ============ stdlib: encoding ============ */
void muss_rt_enc_base64_encode(const MussStr* s, MussStr* out) { *out = muss_enc_base64_encode(*s); }
void muss_rt_enc_base64_decode(const MussStr* s, MussStr* out) { *out = muss_enc_base64_decode(*s); }
void muss_rt_enc_hex_encode(const MussStr* s, MussStr* out) { *out = muss_enc_hex_encode(*s); }
void muss_rt_enc_hex_decode(const MussStr* s, MussStr* out) { *out = muss_enc_hex_decode(*s); }
void muss_rt_enc_url_encode(const MussStr* s, MussStr* out) { *out = muss_enc_url_encode(*s); }
void muss_rt_enc_url_decode(const MussStr* s, MussStr* out) { *out = muss_enc_url_decode(*s); }

/* ============ stdlib: term ============ */
int8_t muss_rt_term_enable_ansi(void) { return muss_term_enable_ansi() ? 1 : 0; }
int8_t muss_rt_term_is_tty(void) { return muss_term_is_tty() ? 1 : 0; }
void muss_rt_term_red(const MussStr* s, MussStr* out) { *out = muss_term_red(*s); }
void muss_rt_term_green(const MussStr* s, MussStr* out) { *out = muss_term_green(*s); }
void muss_rt_term_yellow(const MussStr* s, MussStr* out) { *out = muss_term_yellow(*s); }
void muss_rt_term_blue(const MussStr* s, MussStr* out) { *out = muss_term_blue(*s); }
void muss_rt_term_magenta(const MussStr* s, MussStr* out) { *out = muss_term_magenta(*s); }
void muss_rt_term_cyan(const MussStr* s, MussStr* out) { *out = muss_term_cyan(*s); }
void muss_rt_term_gray(const MussStr* s, MussStr* out) { *out = muss_term_gray(*s); }
void muss_rt_term_bold(const MussStr* s, MussStr* out) { *out = muss_term_bold(*s); }
void muss_rt_term_dim(const MussStr* s, MussStr* out) { *out = muss_term_dim(*s); }
void muss_rt_term_underline(const MussStr* s, MussStr* out) { *out = muss_term_underline(*s); }
void muss_rt_term_strip_ansi(const MussStr* s, MussStr* out) { *out = muss_term_strip_ansi(*s); }

/* ============ stdlib: csv ============ */
void muss_rt_csv_parse_line(const MussStr* s, MussListRaw* out) { muss_lstr_to_raw(muss_csv_parse_line(*s), out); }
void muss_rt_csv_stringify_line(const MussListRaw* l, MussStr* out) { *out = muss_csv_stringify_line(muss_raw_to_lstr(l)); }

/* ============ stdlib: json ============ */
void muss_rt_json_escape(const MussStr* s, MussStr* out) { *out = muss_json_escape(*s); }
int8_t muss_rt_json_is_valid(const MussStr* s) { return muss_json_is_valid(*s) ? 1 : 0; }
void muss_rt_json_get(const MussStr* s, const MussStr* k, MussStr* out) { *out = muss_json_get(*s, *k); }
void* muss_rt_json_parse_map(const MussStr* s) {
    MussMap_str_str cm = muss_json_parse_map(*s);
    void* dm = muss_rt_map_new(3, (int64_t)sizeof(MussStr), (int64_t)sizeof(MussStr), cm.len > 0 ? cm.len : 8);
    for (int64_t i = 0; i < cm.cap; i++) {
        if (cm.states[i] == 1) muss_rt_map_set(dm, &cm.keys[i], &cm.vals[i]);
    }
    free(cm.keys); free(cm.vals); free(cm.states);
    return dm;
}
void muss_rt_json_stringify_map(void* dm, MussStr* out) {
    MussDynMap* m = (MussDynMap*)dm;
    MussStr acc = muss_str_lit("{", 1);
    bool first = true;
    for (int64_t i = 0; i < m->cap; i++) {
        if (m->states[i] != 1) continue;
        if (!first) acc = muss_str_concat(acc, muss_str_lit(", ", 2));
        first = false;
        const MussStr* k = (const MussStr*)(m->keys + (size_t)i * (size_t)m->key_size);
        const MussStr* v = (const MussStr*)(m->vals + (size_t)i * (size_t)m->val_size);
        acc = muss_str_concat(acc, muss_str_lit("\"", 1));
        acc = muss_str_concat(acc, muss_json_escape(*k));
        acc = muss_str_concat(acc, muss_str_lit("\": \"", 4));
        acc = muss_str_concat(acc, muss_json_escape(*v));
        acc = muss_str_concat(acc, muss_str_lit("\"", 1));
    }
    *out = muss_str_concat(acc, muss_str_lit("}", 1));
}
void muss_rt_json_stringify_list_int(const MussListRaw* l, MussStr* out) {
    *out = muss_json_stringify_list_int(muss_raw_to_li64(l));
}
void muss_rt_json_stringify_list_str(const MussListRaw* l, MussStr* out) {
    *out = muss_json_stringify_list_str(muss_raw_to_lstr(l));
}

/* ============ stdlib: time ============ */
double muss_rt_time_now_ms(void) { return muss_time_now_ms(); }
double muss_rt_time_now_us(void) { return muss_time_now_us(); }
int64_t muss_rt_time_now_ns(void) { return muss_time_now_ns(); }
int64_t muss_rt_time_epoch_sec(void) { return muss_time_epoch_sec(); }
void muss_rt_time_iso_utc(MussStr* out) { *out = muss_time_iso_utc(); }
void muss_rt_time_format_duration(double ms, MussStr* out) { *out = muss_time_format_duration(ms); }
void muss_rt_time_sleep_ms(int64_t ms) { muss_time_sleep_ms(ms); }

/* ============ stdlib: rand ============ */
void muss_rt_rand_seed(int64_t s) { muss_rand_seed(s); }
int64_t muss_rt_rand_int_range(int64_t lo, int64_t hi) { return muss_rand_int_range(lo, hi); }
double muss_rt_rand_float01(void) { return muss_rand_float01(); }
int8_t muss_rt_rand_chance(double p) { return muss_rand_chance(p) ? 1 : 0; }

/* ============ stdlib: boost ============ */
int64_t muss_rt_boost_sum_int(const MussListRaw* l) { return muss_boost_sum_int(muss_raw_to_li64(l)); }
double muss_rt_boost_sum_float(const MussListRaw* l) { return muss_boost_sum_float(muss_raw_to_lf64(l)); }
double muss_rt_boost_dot(const MussListRaw* a, const MussListRaw* b) { return muss_boost_dot(muss_raw_to_lf64(a), muss_raw_to_lf64(b)); }
void muss_rt_boost_scale(const MussListRaw* a, double k, MussListRaw* out) { muss_lf64_to_raw(muss_boost_scale(muss_raw_to_lf64(a), k), out); }
void muss_rt_boost_fill_int(int64_t n, int64_t v, MussListRaw* out) { muss_li64_to_raw(muss_boost_fill_int(n, v), out); }
void muss_rt_boost_fill_float(int64_t n, double v, MussListRaw* out) { muss_lf64_to_raw(muss_boost_fill_float(n, v), out); }
void muss_rt_boost_range_list(int64_t a, int64_t b, MussListRaw* out) { muss_li64_to_raw(muss_boost_range_list(a, b), out); }
void muss_rt_boost_add_vec(const MussListRaw* a, const MussListRaw* b, MussListRaw* out) { muss_lf64_to_raw(muss_boost_add_vec(muss_raw_to_lf64(a), muss_raw_to_lf64(b)), out); }
void muss_rt_boost_mul_vec(const MussListRaw* a, const MussListRaw* b, MussListRaw* out) { muss_lf64_to_raw(muss_boost_mul_vec(muss_raw_to_lf64(a), muss_raw_to_lf64(b)), out); }
void muss_rt_boost_fma_vec(const MussListRaw* a, const MussListRaw* b, const MussListRaw* c, MussListRaw* out) { muss_lf64_to_raw(muss_boost_fma_vec(muss_raw_to_lf64(a), muss_raw_to_lf64(b), muss_raw_to_lf64(c)), out); }
double muss_rt_boost_norm(const MussListRaw* a) { return muss_boost_norm(muss_raw_to_lf64(a)); }
double muss_rt_boost_min_float(const MussListRaw* a) { return muss_boost_min_float(muss_raw_to_lf64(a)); }
double muss_rt_boost_max_float(const MussListRaw* a) { return muss_boost_max_float(muss_raw_to_lf64(a)); }
int64_t muss_rt_boost_min_int(const MussListRaw* a) { return muss_boost_min_int(muss_raw_to_li64(a)); }
int64_t muss_rt_boost_max_int(const MussListRaw* a) { return muss_boost_max_int(muss_raw_to_li64(a)); }
void muss_rt_boost_matmul(const MussListRaw* a, const MussListRaw* b, int64_t n, MussListRaw* out) { muss_lf64_to_raw(muss_boost_matmul(muss_raw_to_lf64(a), muss_raw_to_lf64(b), n), out); }
int64_t muss_rt_boost_threads(void) { return muss_boost_threads(); }
"#;
