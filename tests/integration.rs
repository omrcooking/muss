use muss::driver::{self, Backend, BuildOptions};
use muss::gus;
use muss::optimize::OptLevel;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn run_muss(src: &str, opt_level: OptLevel, extra_args: &[&str]) -> String {
    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let unique = format!(
        "{}_{}_{}",
        std::process::id(),
        id,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let tmp_dir = std::env::temp_dir().join(format!("muss_test_{}", unique));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let src_path = tmp_dir.join(format!("prog_{}.muss", id));
    let exe_path = tmp_dir.join(if cfg!(windows) {
        format!("prog_{}.exe", id)
    } else {
        format!("prog_{}", id)
    });
    std::fs::write(&src_path, src).unwrap();

    let res = driver::build(&BuildOptions {
        input: src_path.clone(),
        output: Some(exe_path.clone()),
        opt_level,
        backend: Backend::Llvm,
        cc: "gcc".to_string(),
        keep_c: false,
        keep_ir: false,
        report: false,
        print_meta_logs: false,
        jobs: 4,
        shards: None,
        lto: true,
        dep_paths: Vec::new(),
        macc_strict: false,
        skip_macc: false,
    })
    .unwrap_or_else(|e| panic!("Muss derleme hatası:\n{}\n--- SOURCE ---\n{}", e, src));

    let output = Command::new(&res.exe_path)
        .args(extra_args)
        .output()
        .expect("compiled binary failed to launch");

    let _ = std::fs::remove_dir_all(&tmp_dir);

    assert!(
        output.status.success(),
        "Program başarısız oldu!\nstderr: {}\nstdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

#[test]
fn test_pythonic_syntax_basics() {
    let src = r#"
x = 10
y = 3
print(f"div={x // y}, pow={2 ** 5}, tern={'big' if x > y else 'small'}")
s = "Merhaba Muss"
print(f"slice={s[0:7]}, last={s[-1]}")
match y:
    case 1:
        print("one")
    case 3:
        print("three")
    case _:
        print("other")
nums = [5, 2, 9, 1]
nums.sort()
print(f"sorted_first={nums[0]}, last={nums[-1]}, len={len(nums)}")
"#;
    let out = run_muss(src, OptLevel::Boost1, &[]);
    assert!(out.contains("div=3, pow=32, tern=big"), "out={}", out);
    assert!(out.contains("slice=Merhaba, last=s"), "out={}", out);
    assert!(out.contains("three"), "out={}", out);
    assert!(out.contains("sorted_first=1, last=9, len=4"), "out={}", out);
}

#[test]
fn test_meta_fn_baked_at_compile_time() {
    let src = r#"
meta fn fact(n: int) -> int:
    if n <= 1:
        return 1
    return n * fact(n - 1)

meta const F10 = fact(10)
meta:
    @assert(F10 == 3628800, "math broken")

print(F10)
"#;
    let (c_src, meta_stats, _, _) =
        driver::compile_source_to_c(src, &PathBuf::from("test.muss"), OptLevel::Overboost, false)
            .unwrap();
    assert!(meta_stats.meta_calls_evaluated >= 1);
    assert_eq!(meta_stats.meta_consts_baked, 1);
    assert_eq!(meta_stats.meta_asserts_passed, 1);
    assert!(
        c_src.contains("3628800LL"),
        "Expected baked literal 3628800LL in generated C"
    );
    assert!(
        !c_src.contains("mf_fact"),
        "meta fn should not exist at runtime"
    );
    let out = run_muss(src, OptLevel::Overboost, &[]);
    assert_eq!(out.trim(), "3628800");
}

#[test]
fn test_meta_assert_fails_compile() {
    let src = r#"
meta:
    @assert(2 + 2 == 5, "boom")
print("should not reach")
"#;
    let res = driver::compile_source_to_c(src, &PathBuf::from("fail.muss"), OptLevel::Boost1, false);
    assert!(res.is_err());
    assert!(res.unwrap_err().contains("boom"));
}

#[test]
fn test_derive_fields_typeof_meta_when() {
    let src = r#"
@derive(Show, Eq, Clone)
struct Box2:
    w: int
    h: int

a = Box2(w: 4, h: 7)
b = a.clone()
print(f"{a}|{a == b}|{@field_count(Box2)}|{@fields(Box2).join(',')}|{@type_of(a)}")
meta when @overboost_enabled():
    print("OB=1")
else:
    print("OB=0")
"#;
    let out_norm = run_muss(src, OptLevel::Boost1, &[]);
    assert!(out_norm.contains("Box2(w=4, h=7)|true|2|w,h|Box2"), "out={}", out_norm);
    assert!(out_norm.contains("OB=0"), "out={}", out_norm);

    let out_ob = run_muss(src, OptLevel::Overboost, &[]);
    assert!(out_ob.contains("OB=1"), "out={}", out_ob);
}

#[test]
fn test_memo_fib_45_fast() {
    let src = r#"
@memo
fn fib(n: int) -> int:
    if n <= 1:
        return n
    return fib(n - 1) + fib(n - 2)

print(fib(45))
"#;
    let t0 = Instant::now();
    let out = run_muss(src, OptLevel::Overboost, &[]);
    let elapsed = t0.elapsed();
    assert_eq!(out.trim(), "1134903170");
    // Includes compile + run, still should be very quick
    assert!(elapsed.as_secs() < 10, "fib(45) took too long: {:?}", elapsed);
}

#[test]
fn test_tail_call_optimization() {
    let src = r#"
fn tco_sum(n: int, acc: int) -> int:
    if n <= 0:
        return acc
    return tco_sum(n - 1, acc + n)

print(tco_sum(200000, 0))
"#;
    let (_, _, opt_stats, _) =
        driver::compile_source_to_c(src, &PathBuf::from("tco.muss"), OptLevel::Overboost, false)
            .unwrap();
    assert!(opt_stats.tail_calls_optimized >= 1, "TCO should trigger");
    let out = run_muss(src, OptLevel::Overboost, &[]);
    assert_eq!(out.trim(), "20000100000");
}

#[test]
fn test_optimizer_stats() {
    let src = r#"
@inline
fn sq(x: int) -> int:
    return x ** 2

fn compute(n: int) -> int:
    if false:
        return 999
    c = 2 + 3 * 4
    s = 0
    @unroll
    for i in 0..4:
        s += sq(n + i)
    return s + c
    return 123

print(compute(1))
"#;
    let (_, _, opt_stats, _) =
        driver::compile_source_to_c(src, &PathBuf::from("opt.muss"), OptLevel::Overboost, false)
            .unwrap();
    assert!(opt_stats.constants_folded > 0, "{:?}", opt_stats);
    assert!(opt_stats.dead_stmts_removed > 0, "{:?}", opt_stats);
    assert!(opt_stats.loops_unrolled > 0, "{:?}", opt_stats);
    assert!(opt_stats.functions_inlined > 0, "{:?}", opt_stats);
    assert!(opt_stats.algebraic_simplifications > 0, "{:?}", opt_stats);
    // 1^2 + 2^2 + 3^2 + 4^2 + 14 = 30 + 14 = 44
    let out = run_muss(src, OptLevel::Overboost, &[]);
    assert_eq!(out.trim(), "44");
}

#[test]
fn test_parallel_openmp_reduction() {
    let src = r#"
total = 0
@parallel
for i in 1..=100000:
    total += i
print(total)
"#;
    let out = run_muss(src, OptLevel::Overboost, &[]);
    assert_eq!(out.trim(), "5000050000");
}

#[test]
fn test_stdlib_modules() {
    let src = r#"
use math
use str
use fs
use time
use sys
use rand
use boost

p = "muss_unit_fs.tmp"
fs.write_file(p, "hello-fs")
content = fs.read_file(p)
fs.remove_file(p)
rand.seed(7)
args = sys.args()
print(f"gcd={math.gcd(12, 8)}|s={str.upper('abc')}|fs={content}|args={len(args)}|dot={boost.dot([1.0,2.0],[3.0,4.0])}|cpu={sys.cpu_count() >= 1}|t={time.epoch_sec() > 0}|r={rand.int_range(1, 10) >= 1}")
"#;
    let out = run_muss(src, OptLevel::Boost1, &["foo", "bar"]);
    assert!(
        out.contains("gcd=4|s=ABC|fs=hello-fs|args=3|dot=11|cpu=true|t=true|r=true"),
        "out={}",
        out
    );
}

#[test]
fn test_multicore_sharded_build() {
    let src = r#"
use sys
use rand

@inline
fn bump(x: int) -> int:
    return x + 1

fn f1(x: int) -> int:
    return bump(x) * 2

fn f2(x: int) -> int:
    return f1(x) + 3

fn f3(x: int) -> int:
    return f2(x) - 1

fn f4(x: int) -> int:
    return f3(x) * 3

fn f5(x: int) -> int:
    return f4(x) + 5

rand.seed(99)
r = rand.int_range(1, 100)
args = sys.args()
print(f"res={f5(10)}|args={len(args)}|r_ok={r >= 1}")
"#;
    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("muss_shard_test_{}_{}", std::process::id(), id));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let src_path = tmp_dir.join("sharded.muss");
    let exe_path = tmp_dir.join(if cfg!(windows) { "sharded.exe" } else { "sharded" });
    std::fs::write(&src_path, src).unwrap();

    let res = driver::build(&BuildOptions {
        input: src_path,
        output: Some(exe_path.clone()),
        opt_level: OptLevel::Overboost,
        backend: Backend::Llvm,
        cc: "gcc".to_string(),
        keep_c: false,
        keep_ir: false,
        report: false,
        print_meta_logs: false,
        jobs: 4,
        shards: Some(4),
        lto: true,
        dep_paths: Vec::new(),
        macc_strict: false,
        skip_macc: false,
    })
    .unwrap();

    assert!(res.shards_compiled >= 4, "expected >=4 shards, got {}", res.shards_compiled);
    let out = Command::new(&exe_path).args(["a", "b"]).output().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    // f1(10)=22, f2=25, f3=24, f4=72, f5=77
    assert!(stdout.contains("res=77|args=3|r_ok=true"), "stdout={}", stdout);
}

#[test]
fn test_multicore_batch_build() {
    let dir = std::path::PathBuf::from("examples");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("muss"))
        .collect();
    files.sort();
    assert!(files.len() >= 5);

    // Copy to temp dir so we don't leave .exe files in examples/
    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("muss_batch_test_{}_{}", std::process::id(), id));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let mut copied = Vec::new();
    for f in files {
        let dest = tmp_dir.join(f.file_name().unwrap());
        std::fs::copy(&f, &dest).unwrap();
        copied.push(dest);
    }

    let mut opts = BuildOptions::with_defaults(copied[0].clone());
    opts.opt_level = OptLevel::Overboost;
    opts.jobs = 4;
    opts.print_meta_logs = false;
    let batch = driver::build_batch(&copied, &opts).unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    assert_eq!(batch.results.len(), copied.len());
}

#[test]
fn test_overboost_block_and_intrinsics() {
    let src = r#"
@align(64)
struct Aligned4:
    a: int
    b: int
    c: int
    d: int

@pure
fn double_it(x: int) -> int:
    return x * 2

@overboost
fn kernel(n: int, base: int) -> int:
    @assume(n >= 0)
    k = 8
    acc = 0
    overboost:
        @simd
        for i in 0..n:
            inv = base * 3 + 5
            if @likely(i != 999999):
                acc += i * k + inv
    return acc

xs = [1.0, 2.0, 3.0, 4.0, 5.0]
overboost:
    @prefetch(xs, 0)
    v = xs[2]
print(f"k={kernel(10, 4)}|v={v}|sz={@sizeof(Aligned4)}|cores={@cpu_cores() >= 1}|p={double_it(21)}")
"#;
    let (_, _, opt_stats, _) =
        driver::compile_source_to_c(src, &PathBuf::from("ob_ext.muss"), OptLevel::Overboost, false)
            .unwrap();
    assert!(opt_stats.constants_propagated > 0, "{:?}", opt_stats);
    assert!(opt_stats.strength_reductions > 0, "{:?}", opt_stats);
    assert!(opt_stats.invariants_hoisted > 0, "{:?}", opt_stats);

    let out = run_muss(src, OptLevel::Overboost, &[]);
    // inv = 17, sum_{i=0..10} (i*8 + 17) = 8*45 + 170 = 360 + 170 = 530
    assert!(out.contains("k=530|v=3|sz=64|cores=true|p=42"), "out={}", out);
}

#[test]
fn test_memo_two_args() {
    let src = r#"
@memo
fn paths(r: int, c: int) -> int:
    if r == 0 or c == 0:
        return 1
    return paths(r - 1, c) + paths(r, c - 1)

print(paths(15, 15))
"#;
    let out = run_muss(src, OptLevel::Overboost, &[]);
    assert_eq!(out.trim(), "155117520");
}

#[test]
fn test_parallel_multi_reduction() {
    let src = r#"
cnt = 0
total = 0
@parallel(dynamic)
for i in 1..=10000:
    if i % 2 == 0:
        cnt += 1
        total += i
print(f"{cnt}|{total}")
"#;
    let out = run_muss(src, OptLevel::Overboost, &[]);
    assert_eq!(out.trim(), "5000|25005000");
}

#[test]
fn test_boost_vectors_and_matmul() {
    let src = r#"
use boost

a = [1.0, 2.0, 3.0, 4.0]
b = [5.0, 6.0, 7.0, 8.0]
c = [1.0, 1.0, 1.0, 1.0]
s = boost.add_vec(a, b)
m = boost.mul_vec(a, b)
fma = boost.fma_vec(a, b, c)
ma = [1.0, 2.0, 3.0, 4.0]
mb = [2.0, 0.0, 1.0, 2.0]
mc = boost.matmul(ma, mb, 2)
print(f"add0={s[0]}|mul3={m[3]}|fma0={fma[0]}|norm={boost.norm([3.0,4.0])}|minf={boost.min_float(b)}|maxf={boost.max_float(b)}|mini={boost.min_int([5,2,9])}|maxi={boost.max_int([5,2,9])}|mc={mc[0]},{mc[1]},{mc[2]},{mc[3]}|thr={boost.threads() >= 1}")
"#;
    let out = run_muss(src, OptLevel::Ultra, &[]);
    assert!(
        out.contains("add0=6|mul3=32|fma0=6|norm=5|minf=5|maxf=8|mini=2|maxi=9|mc=4,4,10,8|thr=true"),
        "out={}",
        out
    );
}

#[test]
fn test_enum_and_type_alias() {
    let src = r#"
type Points = int
enum State:
    Idle
    Running
    Done

p: Points = 42
st = State.Running
print(f"{st}|{p}|{st == State.Running}|{st == State.Done}")
"#;
    let out = run_muss(src, OptLevel::Boost1, &[]);
    assert_eq!(out.trim(), "State.Running|42|true|false");
}

#[test]
fn test_tuple_unpack_and_multi_assign() {
    let src = r#"
fn divmod_pair(a: int, b: int) -> (int, int):
    return (a // b, a % b)

t = divmod_pair(17, 5)
q, r = divmod_pair(17, 5)
x = 1
y = 2
x, y = y, x
print(f"{t.0},{t.1}|{q},{r}|{x},{y}")
"#;
    let out = run_muss(src, OptLevel::Boost1, &[]);
    assert_eq!(out.trim(), "3,2|3,2|2,1");
}

#[test]
fn test_optional_and_coalesce() {
    let src = r#"
fn maybe_val(flag: bool) -> int?:
    if flag:
        return 77
    return none

a = maybe_val(true)
b = maybe_val(false)
c: int? = none
print(f"{a ?? 0}|{b ?? 99}|{a == none}|{b == none}|{c ?? -5}")
"#;
    let out = run_muss(src, OptLevel::Overboost, &[]);
    assert_eq!(out.trim(), "77|99|false|true|-5");
}

#[test]
fn test_sets_and_membership() {
    let src = r#"
s = {10, 20, 20, 30}
s.add(40)
s.remove(20)
xs = [1, 2, 3, 4]
print(f"{len(s)}|{10 in s}|{20 in s}|{20 not in s}|{3 in xs}|{'uss' in 'Muss'}")
"#;
    let out = run_muss(src, OptLevel::Boost1, &[]);
    assert_eq!(out.trim(), "3|true|false|true|true|true");
}

#[test]
fn test_list_comprehension_and_lambdas() {
    let src = r#"
sq = [i * i for i in 1..=5 if i % 2 == 1]
inc = |n: int| n + 1
res = [1, 2, 3, 4].map(inc).filter(|x: int| x > 2)
fn apply(f: fn(int) -> int, v: int) -> int:
    return f(v)
print(f"{sum(sq)}|{len(res)}|{res[0]},{res[-1]}|{apply(|k: int| k * 10, 4)}")
"#;
    let out = run_muss(src, OptLevel::Overboost, &[]);
    assert_eq!(out.trim(), "35|3|3,5|40");
}

#[test]
fn test_try_except_finally_raise() {
    let src = r#"
log = ""
try:
    log += "T"
    raise "oops"
    log += "X"
except e:
    log += ":" + e
finally:
    log += ":F"
print(log)
"#;
    let out = run_muss(src, OptLevel::Boost1, &[]);
    assert_eq!(out.trim(), "T:oops:F");
}

#[test]
fn test_defer_lifo_order() {
    let src = r#"
fn run_it() -> int:
    defer print("first")
    defer print("second")
    print("body")
    return 7

print(run_it())
"#;
    let out = run_muss(src, OptLevel::Boost1, &[]);
    assert_eq!(out.trim(), "body\nsecond\nfirst\n7");
}

#[test]
fn test_default_params_and_enumerate_map_iter() {
    let src = r#"
fn greet(name: str, excited: bool = false) -> str:
    return name + ("!" if excited else ".")

total = 0
for i, v in enumerate([10, 20, 30]):
    total += i + v

m = {"a": 4, "b": 6}
msum = 0
for k, v in m:
    msum += v

print(f"{greet('Muss')}|{greet('Muss', true)}|{total}|{msum}")
"#;
    let out = run_muss(src, OptLevel::Boost1, &[]);
    assert_eq!(out.trim(), "Muss.|Muss!|63|10");
}

#[test]
fn test_json_path_fs_builtins_multiline() {
    let src = r#"
use json
use path
use fs

multi = """a
b"""
m = json.parse_map('{"name": "muss", "n": "42"}')
s_list = json.stringify_list_int([1, 2, 3])
print(f"{len(multi)}|{m['name']}|{s_list}|{json.is_valid('{\"ok\":true}')}|{path.stem('x/y/app.muss')}|{path.ext('x/y/app.muss')}|{chr(66)}|{ord('B')}|{hex(255)}|{bin(5)}|{sum(sorted([3,1,2]))}|{any([false,true])}|{all([true,false])}")
"#;
    let out = run_muss(src, OptLevel::Boost1, &[]);
    assert_eq!(
        out.trim(),
        "3|muss|[1, 2, 3]|true|app|.muss|B|66|0xff|0b101|6|true|false"
    );
}

#[test]
fn test_multifile_module_import() {
    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("muss_mod_test_{}_{}", std::process::id(), id));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    std::fs::write(
        tmp_dir.join("mylib.muss"),
        "fn triple(x: int) -> int:\n    return x * 3\n",
    )
    .unwrap();
    let main_path = tmp_dir.join("main.muss");
    std::fs::write(&main_path, "use \"./mylib.muss\"\nprint(triple(14))\n").unwrap();
    let exe_path = tmp_dir.join(if cfg!(windows) { "main.exe" } else { "main" });

    let res = driver::build(&BuildOptions {
        input: main_path,
        output: Some(exe_path.clone()),
        opt_level: OptLevel::Boost1,
        backend: Backend::Llvm,
        cc: "gcc".to_string(),
        keep_c: false,
        keep_ir: false,
        report: false,
        print_meta_logs: false,
        jobs: 2,
        shards: None,
        lto: false,
        dep_paths: Vec::new(),
        macc_strict: false,
        skip_macc: false,
    })
    .unwrap();
    let out = Command::new(&res.exe_path).output().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
}

#[test]
fn test_stdlib_os_fs_path_time() {
    let src = r#"
use os
use fs
use path
use time

os.set_env("MUSS_TEST_VAR", "hello-xplat")
d = path.join(os.temp_dir(), f"muss_xp_dir_{os.pid()}")
fs.mkdir_all(d)
p = path.join(d, "notes.txt")
fs.write_lines(p, ["one", "two", "three"])
lines = fs.read_lines(p)
p2 = path.join(d, "notes2.txt")
fs.rename(p, p2)
ok = fs.is_dir(d) and fs.is_file(p2) and len(lines) == 3 and fs.exists(p2)
fs.remove_file(p2)
fs.rmdir(d)
norm = path.to_posix(path.normalize("a//b/c.muss"))
we = path.with_ext("app.muss", "bin")
print(f"{ok}|{os.env_or('MUSS_TEST_VAR','no')}|{norm}|{we}|{len(time.iso_utc())}|{time.now_ns() > 0}|{os.pid() > 0}")
"#;
    let out = run_muss(src, OptLevel::Boost1, &[]);
    assert_eq!(out.trim(), "true|hello-xplat|a/b/c.muss|app.bin|20|true|true");
}

#[test]
fn test_stdlib_crypto_known_vectors() {
    let src = r#"
use crypto
h_empty = crypto.sha256("")
h_hello = crypto.sha256("hello")
c = crypto.crc32("123456789")
u = crypto.uuid4()
rh = crypto.random_hex(8)
print(f"{h_empty}|{h_hello}|{c}|{len(u)}|{len(rh)}|{crypto.fnv1a('muss') != 0}")
"#;
    let out = run_muss(src, OptLevel::Overboost, &[]);
    assert_eq!(
        out.trim(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855|2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824|3421780262|36|16|true"
    );
}

#[test]
fn test_stdlib_encoding_and_csv() {
    let src = r#"
use encoding
use csv

b1 = encoding.base64_encode("foobar")
b2 = encoding.base64_encode("f")
b3 = encoding.base64_decode(b1)
h = encoding.hex_encode("Muss")
hd = encoding.hex_decode(h)
u = encoding.url_encode("a b&c=d")
ud = encoding.url_decode(u)
row = csv.parse_line('alice,"new york, us",99')
line = csv.stringify_line(row)
print(f"{b1}|{b2}|{b3}|{hd}|{ud}|{len(row)}|{row[1]}|{line}")
"#;
    let out = run_muss(src, OptLevel::Boost1, &[]);
    assert_eq!(
        out.trim(),
        "Zm9vYmFy|Zg==|foobar|Muss|a b&c=d|3|new york, us|alice,\"new york, us\",99"
    );
}

#[test]
fn test_stdlib_term_ansi() {
    let src = r#"
use term

term.enable_ansi()
s = term.bold(term.green("OK"))
print(f"{term.strip_ansi(s)}|{len(s) > len(term.strip_ansi(s))}")
"#;
    let out = run_muss(src, OptLevel::Boost1, &[]);
    assert_eq!(out.trim(), "OK|true");
}

#[test]
fn test_stdlib_muss_modules() {
    // Runs from an isolated temp directory to verify embedded stdlib resolution!
    let src = r#"
use stats
use algo
use collections
use testing
use cli

xs = [1.0, 2.0, 3.0, 4.0, 5.0]
assert_near(stats_mean(xs), 3.0, 0.001, "mean")
assert_near(stats_median(xs), 3.0, 0.001, "median")
assert_eq_int(binary_search([1, 3, 5, 7, 9], 7) ?? -1, 3, "bs")
assert_eq_int(len(unique_ints([1, 1, 2, 3, 2])), 3, "uniq")
assert_eq_int(prefix_sums([1, 2, 3])[2], 6, "ps")

st = new_int_stack()
st.push_val(5)
st.push_val(9)
assert_eq_int(st.pop_val(), 9, "stk")

q = new_int_queue()
q.enqueue(11)
q.enqueue(22)
assert_eq_int(q.dequeue(), 11, "que")

c = new_counter()
c.inc("x")
c.inc("x")
assert_eq_int(c.count("x"), 2, "cnt")
assert_true(cli_has_flag("--ok"), "flag")
print("STDLIB_MUSS_OK")
"#;
    let out = run_muss(src, OptLevel::Overboost, &["--ok"]);
    assert_eq!(out.trim(), "STDLIB_MUSS_OK");
}

#[test]
fn test_clang_cross_compiler_compat() {
    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("muss_clang_test_{}_{}", std::process::id(), id));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let exe_path = tmp_dir.join(if cfg!(windows) { "xp.exe" } else { "xp" });

    let res = driver::build(&BuildOptions {
        input: PathBuf::from("examples/stdlib_crossplatform.muss"),
        output: Some(exe_path.clone()),
        opt_level: OptLevel::Overboost,
        backend: Backend::C,
        cc: "clang".to_string(),
        keep_c: false,
        keep_ir: false,
        report: false,
        print_meta_logs: false,
        jobs: 4,
        shards: None,
        lto: false,
        dep_paths: Vec::new(),
        macc_strict: false,
        skip_macc: false,
    })
    .unwrap();
    let out = Command::new(&res.exe_path).output().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    assert!(
        out.status.success(),
        "clang binary failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("All cross-platform stdlib checks passed!"), "stdout={}", stdout);
}

#[test]
fn test_llvm_emit_ir_and_no_c() {
    let src = r#"
fn add(a: int, b: int) -> int:
    return a + b

print(add(20, 22))
"#;
    let (ir, _, _, _) = driver::compile_source_to_llvm_ir(
        src,
        PathBuf::from("inline.muss").as_path(),
        OptLevel::Overboost,
        false,
        &[],
    )
    .unwrap();
    assert!(ir.contains("target triple ="), "missing target triple:\n{}", ir);
    assert!(ir.contains("define i64 @mf_add("), "missing @mf_add:\n{}", ir);
    assert!(ir.contains("define i32 @main("), "missing @main:\n{}", ir);
    assert!(!ir.contains("#include <stdio.h>"), "IR must not contain C headers!");
    assert_eq!(run_muss(src, OptLevel::Overboost, &[]).trim(), "42");
}

#[test]
fn test_llvm_sharded_multicore() {
    let src = r#"
fn a(x: int) -> int:
    return x + 1
fn b(x: int) -> int:
    return x * 2
fn c(x: int) -> int:
    return x - 3
fn d(x: int) -> int:
    return a(b(c(x)))
fn e(x: int) -> int:
    return d(x) + 10
print(e(10))
"#;
    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp_dir = std::env::temp_dir().join(format!("muss_llvm_sh_{}_{}", std::process::id(), id));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let src_path = tmp_dir.join("sh.muss");
    let exe_path = tmp_dir.join(if cfg!(windows) { "sh.exe" } else { "sh" });
    std::fs::write(&src_path, src).unwrap();

    let res = driver::build(&BuildOptions {
        input: src_path,
        output: Some(exe_path.clone()),
        opt_level: OptLevel::Overboost,
        backend: Backend::Llvm,
        cc: driver::default_cc(),
        keep_c: false,
        keep_ir: false,
        report: false,
        print_meta_logs: false,
        jobs: 4,
        shards: Some(4),
        lto: false,
        dep_paths: Vec::new(),
        macc_strict: false,
        skip_macc: false,
    })
    .unwrap();
    assert_eq!(res.backend, Backend::Llvm);
    assert!(res.shards_compiled >= 4, "expected >=4 LLVM shards, got {}", res.shards_compiled);
    let out = Command::new(&exe_path).output().unwrap();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    assert!(out.status.success());
    // c(10)=7, b(7)=14, a(14)=15, e(10)=25
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "25");
}

#[test]
fn test_gus_full_workflow() {
    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let ws = std::env::temp_dir().join(format!("muss_gus_ws_{}_{}", std::process::id(), id));
    std::fs::create_dir_all(&ws).unwrap();

    // 1. Create a local path dependency library
    let dep_dir = ws.join("mathx");
    std::fs::create_dir_all(dep_dir.join("src")).unwrap();
    std::fs::write(
        dep_dir.join("src").join("lib.muss"),
        "fn cube(x: int) -> int:\n    return x * x * x\n",
    )
    .unwrap();

    // 2. Scaffold project via `gus new`
    gus::run_args(&["new".into(), "demo".into()], &ws).unwrap();
    let app_dir = ws.join("demo");

    // Wire local dependency into Gus.toml
    let manifest = std::fs::read_to_string(app_dir.join("Gus.toml")).unwrap();
    let updated = manifest.replace(
        "[dependencies]\n",
        "[dependencies]\nmathx = { path = \"../mathx\" }\n",
    );
    std::fs::write(app_dir.join("Gus.toml"), updated).unwrap();
    std::fs::write(
        app_dir.join("src").join("main.muss"),
        "use mathx\nuse \"./lib.muss\"\n\nprint(f\"{greet('gus')}|{cube(3)}\")\n",
    )
    .unwrap();

    // 3. First build (LLVM overboost) -> cache miss
    let flags = gus::GusBuildFlags {
        profile: Some("overboost".into()),
        ..Default::default()
    };
    let (built1, _, opt1, backend1) = gus::build_project(&app_dir, &flags).unwrap();
    assert_eq!(backend1, Backend::Llvm);
    assert_eq!(opt1, OptLevel::Overboost);
    assert_eq!(built1.len(), 1);
    assert!(!built1[0].2, "first build must not be cached");

    let run_out = Command::new(&built1[0].1).output().unwrap();
    assert!(run_out.status.success());
    assert_eq!(String::from_utf8_lossy(&run_out.stdout).trim(), "Hello, gus from demo!|27");

    // 4. Second build -> cache hit!
    let (built2, _, _, _) = gus::build_project(&app_dir, &flags).unwrap();
    assert!(built2[0].2, "second build must hit incremental cache");

    // 5. Run `gus test`
    let (passed, failed) = gus::run_tests(&app_dir, false, None).unwrap();
    assert_eq!(passed, 1);
    assert_eq!(failed, 0);

    // 6. Run `gus task hello`
    gus::run_args(&["task".into(), "hello".into()], &app_dir).unwrap();

    // 7. Run `gus clean`
    gus::clean_project(&app_dir).unwrap();
    assert!(!app_dir.join("build").exists());
    assert!(!app_dir.join(".gus").exists());

    let _ = std::fs::remove_dir_all(&ws);
}

#[test]
fn test_muss_installer_dogfood() {
    let installer_dir = PathBuf::from("installer");
    let flags = gus::GusBuildFlags {
        profile: Some("overboost".into()),
        ..Default::default()
    };
    let (built, _, opt, backend) = gus::build_project(&installer_dir, &flags).unwrap();
    assert_eq!(backend, Backend::Llvm);
    assert_eq!(opt, OptLevel::Overboost);
    let inst_exe = built[0].1.clone();

    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let prefix = std::env::temp_dir().join(format!("muss_inst_test_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&prefix);
    let p_arg = format!("--prefix={}", prefix.display());

    // 1. --help
    let h = Command::new(&inst_exe).arg("--help").output().unwrap();
    assert!(h.status.success());

    // 2. --dry-run must NOT create prefix
    let dr = Command::new(&inst_exe)
        .args([p_arg.as_str(), "--source=.", "--no-path", "--dry-run", "--yes"])
        .output()
        .unwrap();
    assert!(dr.status.success());
    assert!(!prefix.exists(), "dry-run must not create prefix");

    // 3. Full install (unattended with --yes)
    let inst = Command::new(&inst_exe)
        .args([p_arg.as_str(), "--source=.", "--no-path", "--yes"])
        .output()
        .unwrap();
    assert!(
        inst.status.success(),
        "install failed:\n{}\n{}",
        String::from_utf8_lossy(&inst.stdout),
        String::from_utf8_lossy(&inst.stderr)
    );
    let suf = if cfg!(windows) { ".exe" } else { "" };
    let installed_muss = prefix.join("bin").join(format!("muss{}", suf));
    let installed_gus = prefix.join("bin").join(format!("gus{}", suf));
    assert!(installed_muss.exists());
    assert!(installed_gus.exists());
    assert!(prefix.join("manifest.txt").exists());
    assert!(prefix.join("stdlib").join("stats.muss").exists());

    // 4. Execute installed binaries
    assert!(Command::new(&installed_muss).arg("version").output().unwrap().status.success());
    assert!(Command::new(&installed_gus).arg("version").output().unwrap().status.success());

    // 5. --verify SHA-256 manifest
    let ver = Command::new(&inst_exe)
        .args([p_arg.as_str(), "--verify"])
        .output()
        .unwrap();
    assert!(
        ver.status.success(),
        "verify failed:\n{}",
        String::from_utf8_lossy(&ver.stdout)
    );

    // 6. --status
    let st = Command::new(&inst_exe)
        .args([p_arg.as_str(), "--status"])
        .output()
        .unwrap();
    assert!(st.status.success());

    // 7. --uninstall (unattended with --yes)
    let un = Command::new(&inst_exe)
        .args([p_arg.as_str(), "--uninstall", "--yes"])
        .output()
        .unwrap();
    assert!(un.status.success());
    assert!(!prefix.join("manifest.txt").exists());
    assert!(!installed_muss.exists());
    let _ = std::fs::remove_dir_all(&prefix);

    // 8. Interactive wizard (Standart profile: no VS Code, no PATH, confirm)
    use std::io::Write;
    use std::process::Stdio;
    let wiz_prefix = std::env::temp_dir().join(format!("muss_inst_wiz_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&wiz_prefix);
    let wp_arg = format!("--prefix={}", wiz_prefix.display());
    let mut child = Command::new(&inst_exe)
        .args([wp_arg.as_str(), "--source=."])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"\n2\nh\ne\n").unwrap();
    let wout = child.wait_with_output().unwrap();
    assert!(wout.status.success(), "wizard failed: {}", String::from_utf8_lossy(&wout.stderr));
    let wstdout = String::from_utf8_lossy(&wout.stdout);
    assert!(wstdout.contains("1/5"), "missing 1/5:\n{}", wstdout);
    assert!(wstdout.contains("2/5"), "missing 2/5:\n{}", wstdout);
    assert!(wstdout.contains("3/5"), "missing 3/5:\n{}", wstdout);
    assert!(wstdout.contains("5/5"), "missing 5/5:\n{}", wstdout);
    assert!(wiz_prefix.join("bin").join(format!("muss{}", suf)).exists());
    assert!(wiz_prefix.join("stdlib").join("stats.muss").exists());
    assert!(!wiz_prefix.join("vscode").exists(), "Standart profile must skip vscode/");
    let _ = std::fs::remove_dir_all(&wiz_prefix);

    // 9. Interactive wizard cancel
    let cancel_prefix = std::env::temp_dir().join(format!("muss_inst_cancel_{}_{}", std::process::id(), id));
    let _ = std::fs::remove_dir_all(&cancel_prefix);
    let cp_arg = format!("--prefix={}", cancel_prefix.display());
    let mut cchild = Command::new(&inst_exe)
        .args([cp_arg.as_str(), "--source=."])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    cchild.stdin.take().unwrap().write_all(b"\n2\nh\nh\n").unwrap();
    let cout = cchild.wait_with_output().unwrap();
    assert!(cout.status.success());
    assert!(!cancel_prefix.exists(), "cancelled wizard must not create prefix");
}

#[test]
fn test_muss_updater_dogfood() {
    let updater_dir = PathBuf::from("updater");
    let flags = gus::GusBuildFlags {
        profile: Some("overboost".into()),
        ..Default::default()
    };
    let (built, _, opt, backend) = gus::build_project(&updater_dir, &flags).unwrap();
    assert_eq!(backend, Backend::Llvm);
    assert_eq!(opt, OptLevel::Overboost);
    let upd_exe = built[0].1.clone();

    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp = std::env::temp_dir().join(format!("muss_upd_test_{}_{}", std::process::id(), id));
    std::fs::create_dir_all(&tmp).unwrap();
    let newer_json = tmp.join("newer.json");
    let same_json = tmp.join("same.json");
    std::fs::write(&newer_json, r#"{"tag_name":"v0.9.0","name":"Muss v0.9.0"}"#).unwrap();
    std::fs::write(&same_json, r#"{"tag_name":"v0.5.0","name":"Muss v0.5.0"}"#).unwrap();

    // 1. --version & --help
    let ver = Command::new(&upd_exe).arg("--version").output().unwrap();
    assert!(ver.status.success());
    assert!(String::from_utf8_lossy(&ver.stdout).contains("0.5.0"));
    assert!(Command::new(&upd_exe).arg("--help").output().unwrap().status.success());

    // 2. --check with mock newer release
    let chk_new = Command::new(&upd_exe)
        .args([
            &format!("--prefix={}", tmp.display()),
            &format!("--api-file={}", newer_json.display()),
            "--check",
        ])
        .output()
        .unwrap();
    assert!(chk_new.status.success());
    assert!(
        String::from_utf8_lossy(&chk_new.stdout).contains("v0.9.0"),
        "stdout={}",
        String::from_utf8_lossy(&chk_new.stdout)
    );

    // 3. --check with same release
    let chk_same = Command::new(&upd_exe)
        .args([
            &format!("--prefix={}", tmp.display()),
            &format!("--api-file={}", same_json.display()),
            "--check",
        ])
        .output()
        .unwrap();
    assert!(chk_same.status.success());
    assert!(String::from_utf8_lossy(&chk_same.stdout).contains("Up to date"));

    // 4. --auto-check must notify ONLY on stderr and write cache
    let ac1 = Command::new(&upd_exe)
        .args([
            &format!("--prefix={}", tmp.display()),
            &format!("--api-file={}", newer_json.display()),
            "--auto-check",
        ])
        .output()
        .unwrap();
    assert!(ac1.status.success());
    assert!(String::from_utf8_lossy(&ac1.stdout).trim().is_empty(), "auto-check must not write stdout");
    assert!(String::from_utf8_lossy(&ac1.stderr).contains("v0.9.0"));
    assert!(tmp.join("update_check.cache").exists());

    // 5. Cached --auto-check (no --api-file, zero network)
    let ac2 = Command::new(&upd_exe)
        .args([
            &format!("--prefix={}", tmp.display()),
            "--ttl=3600",
            "--auto-check",
        ])
        .output()
        .unwrap();
    assert!(ac2.status.success());
    assert!(String::from_utf8_lossy(&ac2.stderr).contains("v0.9.0"));

    // 6. Verify muss.exe still runs cleanly with auto-check hook active
    let muss_exe = PathBuf::from(if cfg!(windows) {
        "target/release/muss.exe"
    } else {
        "target/release/muss"
    });
    if muss_exe.exists() {
        let mv = Command::new(&muss_exe)
            .arg("version")
            .env("MUSS_NO_UPDATE_CHECK", "1")
            .output()
            .unwrap();
        assert!(mv.status.success());
        assert!(String::from_utf8_lossy(&mv.stdout).contains("muss 0.5.0"));
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_macc_catches_memory_and_safety_bugs() {
    let cases: &[(&str, &str)] = &[
        ("MACC-E001", "xs = [1, 2, 3]\nprint(xs[5])\n"),
        ("MACC-E001", "xs = [1, 2, 3]\noverboost:\n    print(xs[-1])\n"),
        ("MACC-E003", "xs: list[int] = []\nprint(xs.pop())\n"),
        ("MACC-E004", "@align(3)\nstruct Bad:\n    x: int\n"),
        ("MACC-E005", "fn boom(n: int) -> int:\n    return boom(n - 1)\nprint(boom(5))\n"),
        ("MACC-E006", "d = 0\nprint(10 / d)\n"),
        ("MACC-E006", "print(10 % 0)\n"),
        ("MACC-E007", "print(1 << 64)\n"),
        ("MACC-E007", "print(1 >> -1)\n"),
        ("MACC-E008", "fn miss(x: int) -> int:\n    if x > 0:\n        return 1\nprint(miss(0))\n"),
        ("MACC-E009", "break\n"),
        ("MACC-E010", "xs: list[int] = []\n@parallel\nfor i in 0..10:\n    xs.push(i)\n"),
        ("MACC-E011", "struct Counter:\n    n: int\n    fn bad(self):\n        self.n = 1\n"),
        ("MACC-E012", "@pure\nfn impure(x: int) -> int:\n    print(x)\n    return x\nprint(impure(1))\n"),
        ("MACC-E013", "while true:\n    x = 1\n"),
        ("MACC-E014", "@assume(false)\nprint(1)\n"),
        ("MACC-E015", "fn f() -> int:\n    try:\n        return 1\n    finally:\n        return 2\nprint(f())\n"),
    ];

    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp = std::env::temp_dir().join(format!("muss_macc_cases_{}_{}", std::process::id(), id));
    std::fs::create_dir_all(&tmp).unwrap();

    for (i, (expected_code, src)) in cases.iter().enumerate() {
        let sp = tmp.join(format!("bad_{}.muss", i));
        let ep = tmp.join(format!("bad_{}.exe", i));
        std::fs::write(&sp, src).unwrap();
        let res = driver::build(&BuildOptions {
            input: sp,
            output: Some(ep),
            opt_level: OptLevel::Boost1,
            backend: Backend::Llvm,
            cc: driver::default_cc(),
            keep_c: false,
            keep_ir: false,
            report: false,
            print_meta_logs: false,
            jobs: 2,
            shards: None,
            lto: false,
            dep_paths: Vec::new(),
            macc_strict: false,
            skip_macc: false,
        });
        assert!(res.is_err(), "Case {} ({}) should have failed MACC!\n{}", i, expected_code, src);
        let err = res.unwrap_err();
        assert!(
            err.contains(expected_code),
            "Case {} expected {}, got:\n{}\n--- SOURCE ---\n{}",
            i,
            expected_code,
            err,
            src
        );
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_macc_cli_binary() {
    let macc_exe = PathBuf::from(if cfg!(windows) {
        "target/release/macc.exe"
    } else {
        "target/release/macc"
    });
    if !macc_exe.exists() {
        return;
    }

    let rules = Command::new(&macc_exe).arg("rules").output().unwrap();
    assert!(rules.status.success());
    assert!(String::from_utf8_lossy(&rules.stdout).contains("MACC-E001"));

    let ok = Command::new(&macc_exe)
        .arg("examples/hello.muss")
        .output()
        .unwrap();
    assert!(ok.status.success(), "hello.muss failed MACC:\n{}", String::from_utf8_lossy(&ok.stdout));
    assert!(String::from_utf8_lossy(&ok.stdout).contains("100/100"));

    let j = Command::new(&macc_exe)
        .args(["--json", "examples/hello.muss"])
        .output()
        .unwrap();
    assert!(j.status.success());
    let js = String::from_utf8_lossy(&j.stdout);
    assert!(js.contains("\"score\":100"), "json={}", js);

    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let bad = std::env::temp_dir().join(format!("muss_macc_cli_{}_{}.muss", std::process::id(), id));
    std::fs::write(&bad, "print(42 / 0)\n").unwrap();
    let fail = Command::new(&macc_exe).arg(&bad).output().unwrap();
    let _ = std::fs::remove_file(&bad);
    assert!(!fail.status.success(), "macc.exe must exit non-zero on MACC-E006");
    assert!(String::from_utf8_lossy(&fail.stdout).contains("MACC-E006"));
}

#[test]
fn test_selfhost_3stage_bootstrap() {
    let (_rt_path, _) = muss::llvm_rt::ensure_runtime_archive(OptLevel::Overboost, None)
        .expect("runtime archive must build");

    let id = TEST_COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp = std::env::temp_dir().join(format!("muss_sh_boot_{}_{}", std::process::id(), id));
    std::fs::create_dir_all(&tmp).unwrap();
    let suf = if cfg!(windows) { ".exe" } else { "" };

    let stage1_exe = tmp.join(format!("muss_stage1{}", suf));
    let stage2_ll = tmp.join("stage2_emit.ll");
    let stage2_exe = tmp.join(format!("muss_stage2{}", suf));
    let stage3_ll = tmp.join("stage3_emit.ll");
    let hello_exe = tmp.join(format!("hello_s2{}", suf));
    let entry = PathBuf::from("selfhost/src/main.muss");

    // Stage 0 (Rust) -> Stage 1 (Muss)
    let res = driver::build(&BuildOptions {
        input: entry.clone(),
        output: Some(stage1_exe.clone()),
        opt_level: OptLevel::Overboost,
        backend: Backend::Llvm,
        cc: driver::default_cc(),
        keep_c: false,
        keep_ir: false,
        report: false,
        print_meta_logs: false,
        jobs: 4,
        shards: None,
        lto: false,
        dep_paths: Vec::new(),
        macc_strict: false,
        skip_macc: false,
    })
    .expect("Stage 0 -> Stage 1 build must succeed");
    assert_eq!(res.backend, Backend::Llvm);

    // Stage 1 -> Stage 2 IR & executable
    let s1_ir = Command::new(&stage1_exe)
        .args(["emit-ir", "selfhost/src/main.muss", "-o"])
        .arg(&stage2_ll)
        .output()
        .unwrap();
    assert!(
        s1_ir.status.success(),
        "Stage 1 emit-ir failed: {}",
        String::from_utf8_lossy(&s1_ir.stderr)
    );

    let s1_b = Command::new(&stage1_exe)
        .args(["build", "selfhost/src/main.muss", "-o"])
        .arg(&stage2_exe)
        .output()
        .unwrap();
    assert!(
        s1_b.status.success(),
        "Stage 1 build Stage 2 failed: {}",
        String::from_utf8_lossy(&s1_b.stderr)
    );

    // Stage 2 -> Stage 3 IR
    let s2_ir = Command::new(&stage2_exe)
        .args(["emit-ir", "selfhost/src/main.muss", "-o"])
        .arg(&stage3_ll)
        .output()
        .unwrap();
    assert!(
        s2_ir.status.success(),
        "Stage 2 emit-ir failed: {}",
        String::from_utf8_lossy(&s2_ir.stderr)
    );

    // Fixed-point equality check: Stage 2 IR == Stage 3 IR (byte-for-byte)
    let ir2 = std::fs::read(&stage2_ll).unwrap();
    let ir3 = std::fs::read(&stage3_ll).unwrap();
    assert!(ir2.len() > 100_000, "unexpectedly small self-hosted IR: {}", ir2.len());
    assert_eq!(ir2, ir3, "3-stage fixed point failed: stage2.ll != stage3.ll");

    // Stage 2 compiles & executes examples/hello.muss
    let s2_hb = Command::new(&stage2_exe)
        .args(["build", "examples/hello.muss", "-o"])
        .arg(&hello_exe)
        .output()
        .unwrap();
    assert!(
        s2_hb.status.success(),
        "Stage 2 failed to build hello.muss: {}",
        String::from_utf8_lossy(&s2_hb.stderr)
    );
    let hello_out = Command::new(&hello_exe).output().unwrap();
    assert!(hello_out.status.success());
    let stdout = String::from_utf8_lossy(&hello_out.stdout);
    assert!(stdout.contains("Merhaba Muss"), "stdout={}", stdout);
    assert!(stdout.contains("Selam, Dünya!"), "stdout={}", stdout);
    assert!(stdout.contains("durum: iki"), "stdout={}", stdout);

    let _ = std::fs::remove_dir_all(&tmp);
}
