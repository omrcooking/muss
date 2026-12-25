'use strict';

const vscode = require('vscode');
const cp = require('child_process');
const fs = require('fs');
const path = require('path');

const STDLIB_DOCS = {
  math: {
    PI: { sig: 'const PI: float', doc: 'Mathematical constant π (3.141592653589793).' },
    E: { sig: 'const E: float', doc: "Euler's number e (2.718281828459045)." },
    TAU: { sig: 'const TAU: float', doc: 'Mathematical constant τ = 2π.' },
    sqrt: { sig: 'sqrt(x: float) -> float', doc: 'Square root of x.', snippet: 'sqrt(${1:x})' },
    pow: { sig: 'pow(x: float, y: float) -> float', doc: 'Raise x to the power y.', snippet: 'pow(${1:x}, ${2:y})' },
    sin: { sig: 'sin(x: float) -> float', doc: 'Sine (radians).', snippet: 'sin(${1:x})' },
    cos: { sig: 'cos(x: float) -> float', doc: 'Cosine (radians).', snippet: 'cos(${1:x})' },
    tan: { sig: 'tan(x: float) -> float', doc: 'Tangent (radians).', snippet: 'tan(${1:x})' },
    asin: { sig: 'asin(x: float) -> float', doc: 'Arcsine.', snippet: 'asin(${1:x})' },
    acos: { sig: 'acos(x: float) -> float', doc: 'Arccosine.', snippet: 'acos(${1:x})' },
    atan: { sig: 'atan(x: float) -> float', doc: 'Arctangent.', snippet: 'atan(${1:x})' },
    atan2: { sig: 'atan2(y: float, x: float) -> float', doc: '2-argument arctangent.', snippet: 'atan2(${1:y}, ${2:x})' },
    floor: { sig: 'floor(x: float) -> float', doc: 'Largest integer <= x.', snippet: 'floor(${1:x})' },
    ceil: { sig: 'ceil(x: float) -> float', doc: 'Smallest integer >= x.', snippet: 'ceil(${1:x})' },
    round: { sig: 'round(x: float) -> float', doc: 'Round to nearest integer.', snippet: 'round(${1:x})' },
    log: { sig: 'log(x: float) -> float', doc: 'Natural logarithm.', snippet: 'log(${1:x})' },
    log2: { sig: 'log2(x: float) -> float', doc: 'Base-2 logarithm.', snippet: 'log2(${1:x})' },
    log10: { sig: 'log10(x: float) -> float', doc: 'Base-10 logarithm.', snippet: 'log10(${1:x})' },
    exp: { sig: 'exp(x: float) -> float', doc: 'Exponential e^x.', snippet: 'exp(${1:x})' },
    abs: { sig: 'abs(x: float) -> float', doc: 'Floating-point absolute value.', snippet: 'abs(${1:x})' },
    clamp: { sig: 'clamp(x: float, lo: float, hi: float) -> float', doc: 'Clamp x into [lo, hi].', snippet: 'clamp(${1:x}, ${2:lo}, ${3:hi})' },
    lerp: { sig: 'lerp(a: float, b: float, t: float) -> float', doc: 'Linear interpolation between a and b.', snippet: 'lerp(${1:a}, ${2:b}, ${3:t})' },
    gcd: { sig: 'gcd(a: int, b: int) -> int', doc: 'Greatest common divisor.', snippet: 'gcd(${1:a}, ${2:b})' },
    lcm: { sig: 'lcm(a: int, b: int) -> int', doc: 'Least common multiple.', snippet: 'lcm(${1:a}, ${2:b})' },
    is_prime: { sig: 'is_prime(n: int) -> bool', doc: 'Primality test.', snippet: 'is_prime(${1:n})' }
  },
  str: {
    upper: { sig: 'upper(s: str) -> str', doc: 'Convert to uppercase.', snippet: 'upper(${1:s})' },
    lower: { sig: 'lower(s: str) -> str', doc: 'Convert to lowercase.', snippet: 'lower(${1:s})' },
    trim: { sig: 'trim(s: str) -> str', doc: 'Strip leading and trailing whitespace.', snippet: 'trim(${1:s})' },
    split: { sig: 'split(s: str, sep: str) -> list[str]', doc: 'Split string by separator.', snippet: 'split(${1:s}, ${2:sep})' },
    join: { sig: 'join(sep: str, items: list[str]) -> str', doc: 'Join list of strings with separator.', snippet: 'join(${1:sep}, ${2:items})' },
    replace: { sig: 'replace(s: str, from: str, to: str) -> str', doc: 'Replace occurrences of from with to.', snippet: 'replace(${1:s}, ${2:from}, ${3:to})' },
    contains: { sig: 'contains(s: str, sub: str) -> bool', doc: 'Check if substring exists.', snippet: 'contains(${1:s}, ${2:sub})' },
    starts_with: { sig: 'starts_with(s: str, prefix: str) -> bool', doc: 'Check prefix.', snippet: 'starts_with(${1:s}, ${2:prefix})' },
    ends_with: { sig: 'ends_with(s: str, suffix: str) -> bool', doc: 'Check suffix.', snippet: 'ends_with(${1:s}, ${2:suffix})' },
    index_of: { sig: 'index_of(s: str, sub: str) -> int', doc: 'Index of first match or -1.', snippet: 'index_of(${1:s}, ${2:sub})' },
    slice: { sig: 'slice(s: str, start: int, end: int) -> str', doc: 'Substring slice.', snippet: 'slice(${1:s}, ${2:start}, ${3:end})' },
    repeat: { sig: 'repeat(s: str, n: int) -> str', doc: 'Repeat string n times.', snippet: 'repeat(${1:s}, ${2:n})' },
    reverse: { sig: 'reverse(s: str) -> str', doc: 'Reverse string.', snippet: 'reverse(${1:s})' },
    len: { sig: 'len(s: str) -> int', doc: 'Length in bytes.', snippet: 'len(${1:s})' }
  },
  io: {
    read_line: { sig: 'read_line() -> str', doc: 'Read a line from stdin.', snippet: 'read_line()' },
    write: { sig: 'write(s: str)', doc: 'Write to stdout without newline.', snippet: 'write(${1:s})' },
    writeln: { sig: 'writeln(s: str)', doc: 'Write to stdout with newline.', snippet: 'writeln(${1:s})' },
    eprintln: { sig: 'eprintln(s: str)', doc: 'Write to stderr with newline.', snippet: 'eprintln(${1:s})' },
    flush: { sig: 'flush()', doc: 'Flush stdout.', snippet: 'flush()' }
  },
  fs: {
    read_file: { sig: 'read_file(path: str) -> str', doc: 'Read entire file contents.', snippet: 'read_file(${1:path})' },
    write_file: { sig: 'write_file(path: str, content: str) -> bool', doc: 'Write string to file.', snippet: 'write_file(${1:path}, ${2:content})' },
    append_file: { sig: 'append_file(path: str, content: str) -> bool', doc: 'Append string to file.', snippet: 'append_file(${1:path}, ${2:content})' },
    exists: { sig: 'exists(path: str) -> bool', doc: 'Check if file exists.', snippet: 'exists(${1:path})' },
    remove_file: { sig: 'remove_file(path: str) -> bool', doc: 'Delete file.', snippet: 'remove_file(${1:path})' }
  },
  time: {
    now_ms: { sig: 'now_ms() -> float', doc: 'Monotonic clock in milliseconds.', snippet: 'now_ms()' },
    now_us: { sig: 'now_us() -> float', doc: 'Monotonic clock in microseconds.', snippet: 'now_us()' },
    epoch_sec: { sig: 'epoch_sec() -> int', doc: 'Unix epoch seconds.', snippet: 'epoch_sec()' },
    sleep_ms: { sig: 'sleep_ms(ms: int)', doc: 'Sleep for ms milliseconds.', snippet: 'sleep_ms(${1:100})' }
  },
  sys: {
    args: { sig: 'args() -> list[str]', doc: 'Command-line arguments.', snippet: 'args()' },
    env: { sig: 'env(key: str) -> str', doc: 'Read environment variable.', snippet: 'env(${1:"KEY"})' },
    exit: { sig: 'exit(code: int)', doc: 'Terminate process with exit code.', snippet: 'exit(${1:0})' },
    os_name: { sig: 'os_name() -> str', doc: 'Operating system name (windows/linux/macos).', snippet: 'os_name()' },
    cpu_count: { sig: 'cpu_count() -> int', doc: 'Number of logical CPU cores.', snippet: 'cpu_count()' }
  },
  rand: {
    seed: { sig: 'seed(s: int)', doc: 'Seed PRNG (SplitMix64).', snippet: 'seed(${1:42})' },
    int_range: { sig: 'int_range(lo: int, hi: int) -> int', doc: 'Inclusive random integer in [lo, hi].', snippet: 'int_range(${1:lo}, ${2:hi})' },
    float01: { sig: 'float01() -> float', doc: 'Random float in [0, 1).', snippet: 'float01()' },
    chance: { sig: 'chance(p: float) -> bool', doc: 'Return true with probability p.', snippet: 'chance(${1:0.5})' }
  },
  boost: {
    sum_int: { sig: 'sum_int(xs: list[int]) -> int', doc: 'Vectorized/OpenMP integer sum.', snippet: 'sum_int(${1:xs})' },
    sum_float: { sig: 'sum_float(xs: list[float]) -> float', doc: 'Vectorized/OpenMP float sum.', snippet: 'sum_float(${1:xs})' },
    dot: { sig: 'dot(a: list[float], b: list[float]) -> float', doc: 'Parallel SIMD dot product.', snippet: 'dot(${1:a}, ${2:b})' },
    scale: { sig: 'scale(a: list[float], k: float) -> list[float]', doc: 'Multiply vector elements by scalar k.', snippet: 'scale(${1:a}, ${2:k})' },
    add_vec: { sig: 'add_vec(a: list[float], b: list[float]) -> list[float]', doc: 'Element-wise vector addition.', snippet: 'add_vec(${1:a}, ${2:b})' },
    mul_vec: { sig: 'mul_vec(a: list[float], b: list[float]) -> list[float]', doc: 'Element-wise vector multiplication.', snippet: 'mul_vec(${1:a}, ${2:b})' },
    fma_vec: { sig: 'fma_vec(a: list[float], b: list[float], c: list[float]) -> list[float]', doc: 'Fused multiply-add: a[i]*b[i] + c[i].', snippet: 'fma_vec(${1:a}, ${2:b}, ${3:c})' },
    norm: { sig: 'norm(a: list[float]) -> float', doc: 'Euclidean L2 vector norm.', snippet: 'norm(${1:a})' },
    min_int: { sig: 'min_int(xs: list[int]) -> int', doc: 'Minimum integer in list.', snippet: 'min_int(${1:xs})' },
    max_int: { sig: 'max_int(xs: list[int]) -> int', doc: 'Maximum integer in list.', snippet: 'max_int(${1:xs})' },
    min_float: { sig: 'min_float(xs: list[float]) -> float', doc: 'Minimum float in list.', snippet: 'min_float(${1:xs})' },
    max_float: { sig: 'max_float(xs: list[float]) -> float', doc: 'Maximum float in list.', snippet: 'max_float(${1:xs})' },
    matmul: { sig: 'matmul(a: list[float], b: list[float], n: int) -> list[float]', doc: 'Cache-friendly IKJ parallel N×N matrix multiplication.', snippet: 'matmul(${1:a}, ${2:b}, ${3:n})' },
    fill_int: { sig: 'fill_int(n: int, val: int) -> list[int]', doc: 'Allocate integer list of length n filled with val.', snippet: 'fill_int(${1:n}, ${2:0})' },
    fill_float: { sig: 'fill_float(n: int, val: float) -> list[float]', doc: 'Allocate float list of length n filled with val.', snippet: 'fill_float(${1:n}, ${2:0.0})' },
    range_list: { sig: 'range_list(start: int, end: int) -> list[int]', doc: 'Generate list [start, ..., end-1].', snippet: 'range_list(${1:0}, ${2:n})' },
    threads: { sig: 'threads() -> int', doc: 'Active OpenMP / CPU thread count.', snippet: 'threads()' }
  },
  json: {
    parse_map: { sig: 'parse_map(s: str) -> map[str, str]', doc: 'Parse flat JSON object into map[str, str].', snippet: 'parse_map(${1:s})' },
    get: { sig: 'get(s: str, key: str) -> str', doc: 'Extract key value from JSON object string.', snippet: 'get(${1:s}, ${2:"key"})' },
    stringify_map: { sig: 'stringify_map(m: map[str, str]) -> str', doc: 'Serialize map[str, str] to JSON string.', snippet: 'stringify_map(${1:m})' },
    stringify_list_int: { sig: 'stringify_list_int(xs: list[int]) -> str', doc: 'Serialize list[int] to JSON array string.', snippet: 'stringify_list_int(${1:xs})' },
    stringify_list_str: { sig: 'stringify_list_str(xs: list[str]) -> str', doc: 'Serialize list[str] to JSON array string.', snippet: 'stringify_list_str(${1:xs})' },
    escape: { sig: 'escape(s: str) -> str', doc: 'Escape special characters for JSON strings.', snippet: 'escape(${1:s})' },
    is_valid: { sig: 'is_valid(s: str) -> bool', doc: 'Validate balanced JSON syntax.', snippet: 'is_valid(${1:s})' }
  },
  path: {
    join: { sig: 'join(a: str, b: str) -> str', doc: 'Join two path segments.', snippet: 'join(${1:a}, ${2:b})' },
    basename: { sig: 'basename(p: str) -> str', doc: 'File name portion of path.', snippet: 'basename(${1:p})' },
    dirname: { sig: 'dirname(p: str) -> str', doc: 'Directory portion of path.', snippet: 'dirname(${1:p})' },
    ext: { sig: 'ext(p: str) -> str', doc: 'File extension including dot.', snippet: 'ext(${1:p})' },
    stem: { sig: 'stem(p: str) -> str', doc: 'File name without extension.', snippet: 'stem(${1:p})' },
    is_abs: { sig: 'is_abs(p: str) -> bool', doc: 'Check if path is absolute.', snippet: 'is_abs(${1:p})' },
    normalize: { sig: 'normalize(p: str) -> str', doc: 'Collapse duplicate separators to OS format.', snippet: 'normalize(${1:p})' },
    to_posix: { sig: 'to_posix(p: str) -> str', doc: 'Convert backslashes to forward slashes.', snippet: 'to_posix(${1:p})' },
    with_ext: { sig: 'with_ext(p: str, ext: str) -> str', doc: 'Replace file extension.', snippet: 'with_ext(${1:p}, ${2:"exe"})' }
  },
  os: {
    name: { sig: 'name() -> str', doc: 'OS name (windows/macos/linux).', snippet: 'name()' },
    arch: { sig: 'arch() -> str', doc: 'CPU architecture (x86_64/aarch64/...).', snippet: 'arch()' },
    is_windows: { sig: 'is_windows() -> bool', doc: 'True on Windows.', snippet: 'is_windows()' },
    is_macos: { sig: 'is_macos() -> bool', doc: 'True on macOS.', snippet: 'is_macos()' },
    is_linux: { sig: 'is_linux() -> bool', doc: 'True on Linux.', snippet: 'is_linux()' },
    is_unix: { sig: 'is_unix() -> bool', doc: 'True on macOS/Linux.', snippet: 'is_unix()' },
    path_sep: { sig: 'path_sep() -> str', doc: 'OS path separator (\\ or /).', snippet: 'path_sep()' },
    line_ending: { sig: 'line_ending() -> str', doc: 'OS line ending (\\r\\n or \\n).', snippet: 'line_ending()' },
    pid: { sig: 'pid() -> int', doc: 'Current process ID.', snippet: 'pid()' },
    cpu_count: { sig: 'cpu_count() -> int', doc: 'Logical CPU core count.', snippet: 'cpu_count()' },
    cwd: { sig: 'cwd() -> str', doc: 'Current working directory.', snippet: 'cwd()' },
    chdir: { sig: 'chdir(path: str) -> bool', doc: 'Change working directory.', snippet: 'chdir(${1:path})' },
    home_dir: { sig: 'home_dir() -> str', doc: 'User home directory.', snippet: 'home_dir()' },
    temp_dir: { sig: 'temp_dir() -> str', doc: 'OS temporary directory.', snippet: 'temp_dir()' },
    env: { sig: 'env(key: str) -> str', doc: 'Read environment variable.', snippet: 'env(${1:"KEY"})' },
    env_or: { sig: 'env_or(key: str, default: str) -> str', doc: 'Read env var or fallback.', snippet: 'env_or(${1:"KEY"}, ${2:"default"})' },
    set_env: { sig: 'set_env(key: str, val: str) -> bool', doc: 'Set environment variable.', snippet: 'set_env(${1:"KEY"}, ${2:"VAL"})' },
    exec: { sig: 'exec(cmd: str) -> int', doc: 'Run shell command, return exit code.', snippet: 'exec(${1:"echo hi"})' },
    exec_output: { sig: 'exec_output(cmd: str) -> str', doc: 'Run shell command and capture stdout.', snippet: 'exec_output(${1:"echo hi"})' },
    exit: { sig: 'exit(code: int)', doc: 'Exit process.', snippet: 'exit(${1:0})' },
    args: { sig: 'args() -> list[str]', doc: 'CLI arguments.', snippet: 'args()' }
  },
  crypto: {
    sha256: { sig: 'sha256(s: str) -> str', doc: 'FIPS 180-4 SHA-256 hex digest.', snippet: 'sha256(${1:s})' },
    crc32: { sig: 'crc32(s: str) -> int', doc: 'IEEE 802.3 CRC-32 checksum.', snippet: 'crc32(${1:s})' },
    fnv1a: { sig: 'fnv1a(s: str) -> int', doc: '64-bit FNV-1a fast hash.', snippet: 'fnv1a(${1:s})' },
    uuid4: { sig: 'uuid4() -> str', doc: 'Generate RFC 4122 UUID v4.', snippet: 'uuid4()' },
    random_hex: { sig: 'random_hex(nbytes: int) -> str', doc: 'Generate random hex token.', snippet: 'random_hex(${1:16})' }
  },
  encoding: {
    base64_encode: { sig: 'base64_encode(s: str) -> str', doc: 'Encode string to Base64.', snippet: 'base64_encode(${1:s})' },
    base64_decode: { sig: 'base64_decode(s: str) -> str', doc: 'Decode Base64 string.', snippet: 'base64_decode(${1:s})' },
    hex_encode: { sig: 'hex_encode(s: str) -> str', doc: 'Encode string bytes to hex.', snippet: 'hex_encode(${1:s})' },
    hex_decode: { sig: 'hex_decode(s: str) -> str', doc: 'Decode hex string to bytes.', snippet: 'hex_decode(${1:s})' },
    url_encode: { sig: 'url_encode(s: str) -> str', doc: 'Percent-encode URL component.', snippet: 'url_encode(${1:s})' },
    url_decode: { sig: 'url_decode(s: str) -> str', doc: 'Decode percent-encoded URL component.', snippet: 'url_decode(${1:s})' }
  },
  term: {
    enable_ansi: { sig: 'enable_ansi() -> bool', doc: 'Enable VT100 ANSI colors on Windows.', snippet: 'enable_ansi()' },
    is_tty: { sig: 'is_tty() -> bool', doc: 'True if stdout is a terminal.', snippet: 'is_tty()' },
    red: { sig: 'red(s: str) -> str', doc: 'ANSI red text.', snippet: 'red(${1:s})' },
    green: { sig: 'green(s: str) -> str', doc: 'ANSI green text.', snippet: 'green(${1:s})' },
    yellow: { sig: 'yellow(s: str) -> str', doc: 'ANSI yellow text.', snippet: 'yellow(${1:s})' },
    blue: { sig: 'blue(s: str) -> str', doc: 'ANSI blue text.', snippet: 'blue(${1:s})' },
    magenta: { sig: 'magenta(s: str) -> str', doc: 'ANSI magenta text.', snippet: 'magenta(${1:s})' },
    cyan: { sig: 'cyan(s: str) -> str', doc: 'ANSI cyan text.', snippet: 'cyan(${1:s})' },
    gray: { sig: 'gray(s: str) -> str', doc: 'ANSI gray text.', snippet: 'gray(${1:s})' },
    bold: { sig: 'bold(s: str) -> str', doc: 'ANSI bold text.', snippet: 'bold(${1:s})' },
    dim: { sig: 'dim(s: str) -> str', doc: 'ANSI dim text.', snippet: 'dim(${1:s})' },
    underline: { sig: 'underline(s: str) -> str', doc: 'ANSI underlined text.', snippet: 'underline(${1:s})' },
    strip_ansi: { sig: 'strip_ansi(s: str) -> str', doc: 'Remove ANSI escape sequences.', snippet: 'strip_ansi(${1:s})' }
  },
  csv: {
    parse_line: { sig: 'parse_line(line: str) -> list[str]', doc: 'Parse RFC 4180 CSV line.', snippet: 'parse_line(${1:line})' },
    stringify_line: { sig: 'stringify_line(fields: list[str]) -> str', doc: 'Format fields as CSV line.', snippet: 'stringify_line(${1:fields})' }
  }
};

const AT_ITEMS = [
  { name: 'overboost', kind: 'Decorator', doc: 'Mark function, struct, or loop for Overboost optimization. Optional mode: simd, parallel.', snippet: 'overboost' },
  { name: 'inline', kind: 'Decorator', doc: 'Force AST & C always_inline inlining (shared in header during sharded builds).', snippet: 'inline' },
  { name: 'unroll', kind: 'Decorator', doc: 'Unroll constant-bound for loop at compile time or emit #pragma GCC unroll.', snippet: 'unroll(${1:8})' },
  { name: 'parallel', kind: 'Decorator', doc: 'Parallelize loop with OpenMP. Supports @parallel(dynamic) and multi-variable reductions.', snippet: 'parallel' },
  { name: 'simd', kind: 'Decorator', doc: 'Emit vectorization hint (#pragma GCC ivdep) for tight loops.', snippet: 'simd' },
  { name: 'vectorize', kind: 'Decorator', doc: 'Alias for @simd loop vectorization hint.', snippet: 'vectorize' },
  { name: 'pure', kind: 'Decorator', doc: 'Mark function pure (side-effect free) for LICM and GCC __attribute__((pure)).', snippet: 'pure' },
  { name: 'hot', kind: 'Decorator', doc: 'Emit GCC __attribute__((hot)) for hot execution paths.', snippet: 'hot' },
  { name: 'memo', kind: 'Decorator', doc: 'Auto-memoize 1-arg or 2-arg int recursive functions.', snippet: 'memo' },
  { name: 'derive', kind: 'Decorator', doc: 'Generate struct methods/operators: Show, Eq, Clone.', snippet: 'derive(${1|Show,Eq,Clone|})' },
  { name: 'align', kind: 'Decorator', doc: 'Align struct memory layout to N bytes (e.g. cache-line 64).', snippet: 'align(${1:64})' },
  { name: 'packed', kind: 'Decorator', doc: 'Pack struct fields tightly with no padding.', snippet: 'packed' },
  { name: 'assert', kind: 'Intrinsic', doc: 'Compile-time assertion — fails build if condition is false.', snippet: 'assert(${1:cond}, "${2:message}")' },
  { name: 'log', kind: 'Intrinsic', doc: 'Print message during compile-time meta evaluation.', snippet: 'log(${1:expr})' },
  { name: 'fields', kind: 'Intrinsic', doc: 'Return compile-time list[str] of struct field names.', snippet: 'fields(${1:StructName})' },
  { name: 'field_count', kind: 'Intrinsic', doc: 'Return compile-time number of struct fields.', snippet: 'field_count(${1:StructName})' },
  { name: 'type_of', kind: 'Intrinsic', doc: 'Return resolved static type name of expression as str.', snippet: 'type_of(${1:expr})' },
  { name: 'sizeof', kind: 'Intrinsic', doc: 'Return byte size of type or struct.', snippet: 'sizeof(${1:int})' },
  { name: 'cpu_cores', kind: 'Intrinsic', doc: 'Return compile-time host CPU core count.', snippet: 'cpu_cores()' },
  { name: 'likely', kind: 'Intrinsic', doc: 'Branch prediction hint: condition is likely true.', snippet: 'likely(${1:cond})' },
  { name: 'unlikely', kind: 'Intrinsic', doc: 'Branch prediction hint: condition is unlikely true.', snippet: 'unlikely(${1:cond})' },
  { name: 'assume', kind: 'Intrinsic', doc: 'Optimizer invariant hint (__builtin_unreachable if false in Overboost).', snippet: 'assume(${1:cond})' },
  { name: 'prefetch', kind: 'Intrinsic', doc: 'Prefetch list element into L1 cache.', snippet: 'prefetch(${1:xs}, ${2:idx})' },
  { name: 'env', kind: 'Intrinsic', doc: 'Read environment variable at compile time.', snippet: 'env("${1:KEY}", "${2:default}")' },
  { name: 'include_str', kind: 'Intrinsic', doc: 'Embed UTF-8 file contents as string literal at compile time.', snippet: 'include_str("${1:file.txt}")' },
  { name: 'target', kind: 'Intrinsic', doc: 'Return compile target string (e.g. windows-x86_64).', snippet: 'target()' },
  { name: 'overboost_enabled', kind: 'Intrinsic', doc: 'Return true if compiling with --overboost or --turbo.', snippet: 'overboost_enabled()' },
  { name: 'boost_level', kind: 'Intrinsic', doc: 'Return numeric boost level (0..4).', snippet: 'boost_level()' },
  { name: 'line', kind: 'Intrinsic', doc: 'Current source line number at compile time.', snippet: 'line()' },
  { name: 'file', kind: 'Intrinsic', doc: 'Current source file path at compile time.', snippet: 'file()' }
];

const KEYWORD_DOCS = {
  meta: 'Compile-time execution prefix: `meta fn`, `meta const`, `meta:`, `meta when cond:`.',
  overboost: 'Local Overboost region (`overboost:`) enabling constant propagation, LICM, strength reduction, and fast unchecked non-negative list indexing.',
  match: 'Pattern matching block with `case <expr>:` and `case _:` wildcard.',
  struct: 'Value struct definition with fields and optional methods (`self` / `mut self`). Supports `@derive(Show, Eq, Clone)` and `@align(N)`.',
  print: 'Print one or more values separated by spaces followed by newline.',
  eprint: 'Print one or more values to stderr followed by newline.',
  len: 'Return length of `str`, `list[T]`, or `map[K, V]`.',
  assert: 'Runtime assertion — exits non-zero if condition is false.'
};

/**
 * Parse Muss compiler error output into VS Code Diagnostic entries.
 * Exported for standalone verification tests.
 */
function parseDiagnosticsOutput(output) {
  const results = [];
  if (!output) return results;
  const re = /(?:Hata:\s*)?(?:(\d+):(\d+):\s*)?(.+)/g;
  const lines = output.split(/\r?\n/);
  for (const raw of lines) {
    const line = raw.trim();
    if (!line || line.startsWith('[meta]')) continue;
    const m = /^(?:Hata:\s*)?(\d+):(\d+):\s*(.+)$/.exec(line);
    if (m) {
      results.push({
        line: Math.max(0, parseInt(m[1], 10) - 1),
        col: Math.max(0, parseInt(m[2], 10) - 1),
        message: m[3].trim()
      });
    } else if (/^Hata:\s*(.+)$/.test(line)) {
      results.push({
        line: 0,
        col: 0,
        message: line.replace(/^Hata:\s*/, '').trim()
      });
    }
  }
  void re;
  return results;
}

function getConfig() {
  return vscode.workspace.getConfiguration('muss');
}

function resolveCompiler(doc) {
  const cfg = getConfig();
  const explicit = (cfg.get('compilerPath') || '').trim();
  if (explicit) return explicit;

  const exeName = process.platform === 'win32' ? 'muss.exe' : 'muss';
  const candidates = [];
  if (doc && doc.uri && doc.uri.scheme === 'file') {
    const ws = vscode.workspace.getWorkspaceFolder(doc.uri);
    if (ws) candidates.push(ws.uri.fsPath);
    let dir = path.dirname(doc.uri.fsPath);
    for (let i = 0; i < 4; i++) {
      candidates.push(dir);
      const parent = path.dirname(dir);
      if (parent === dir) break;
      dir = parent;
    }
  }
  if (vscode.workspace.workspaceFolders) {
    for (const wf of vscode.workspace.workspaceFolders) {
      candidates.push(wf.uri.fsPath);
    }
  }
  for (const root of candidates) {
    const rel = path.join(root, 'target', 'release', exeName);
    if (fs.existsSync(rel)) return rel;
    const dbg = path.join(root, 'target', 'debug', exeName);
    if (fs.existsSync(dbg)) return dbg;
  }
  return exeName;
}

function boostFlags(level) {
  switch (level) {
    case 'boost0': return ['--boost=0'];
    case 'boost1': return ['--boost=1'];
    case 'boost2': return ['--boost=2'];
    case 'turbo': return ['--turbo'];
    case 'overboost':
    default: return ['--overboost'];
  }
}

function quoteArg(arg) {
  if (/[\s"]/.test(arg)) {
    return `"${arg.replace(/"/g, '\\"')}"`;
  }
  return arg;
}

function runInTerminal(name, compiler, args) {
  let term = vscode.window.terminals.find((t) => t.name === name);
  if (!term) {
    term = vscode.window.createTerminal({ name });
  }
  term.show(true);
  const cmdStr =
    process.platform === 'win32'
      ? `& ${quoteArg(compiler)} ${args.map(quoteArg).join(' ')}`
      : `${quoteArg(compiler)} ${args.map(quoteArg).join(' ')}`;
  term.sendText(cmdStr, true);
}

function collectDocumentSymbols(doc) {
  const symbols = [];
  const lines = doc.getText().split(/\r?\n/);
  let currentStruct = null;
  let currentStructIndent = 0;

  for (let i = 0; i < lines.length; i++) {
    const text = lines[i];
    const trimmed = text.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    const indent = text.length - text.trimStart().length;

    if (currentStruct && indent <= currentStructIndent && !trimmed.startsWith('@')) {
      currentStruct = null;
    }

    let m = /^struct\s+([A-Za-z_][A-Za-z0-9_]*)\s*:/.exec(trimmed);
    if (m) {
      const range = new vscode.Range(i, indent, i, text.length);
      const sym = new vscode.DocumentSymbol(
        m[1],
        'struct',
        vscode.SymbolKind.Struct,
        range,
        range
      );
      symbols.push(sym);
      currentStruct = sym;
      currentStructIndent = indent;
      continue;
    }

    m = /^(meta\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(([^)]*)\)/.exec(trimmed);
    if (m) {
      const isMeta = Boolean(m[1]);
      const range = new vscode.Range(i, indent, i, text.length);
      const sym = new vscode.DocumentSymbol(
        m[2],
        isMeta ? 'meta fn' : `(${m[3]})`,
        currentStruct ? vscode.SymbolKind.Method : vscode.SymbolKind.Function,
        range,
        range
      );
      if (currentStruct) {
        currentStruct.children.push(sym);
      } else {
        symbols.push(sym);
      }
      continue;
    }

    m = /^meta\s+const\s+([A-Za-z_][A-Za-z0-9_]*)/.exec(trimmed);
    if (m) {
      const range = new vscode.Range(i, indent, i, text.length);
      symbols.push(
        new vscode.DocumentSymbol(
          m[1],
          'meta const',
          vscode.SymbolKind.Constant,
          range,
          range
        )
      );
    }
  }

  return symbols;
}

function activate(context) {
  const diagnostics = vscode.languages.createDiagnosticCollection('muss');
  context.subscriptions.push(diagnostics);

  const statusBar = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 50);
  statusBar.command = 'muss.runOverboost';
  statusBar.text = '$(zap) Muss Overboost';
  statusBar.tooltip = 'Run active .muss file with --overboost (-O!)';
  context.subscriptions.push(statusBar);

  function updateStatusBar(editor) {
    if (editor && editor.document && editor.document.languageId === 'muss') {
      statusBar.show();
    } else {
      statusBar.hide();
    }
  }
  updateStatusBar(vscode.window.activeTextEditor);
  context.subscriptions.push(vscode.window.onDidChangeActiveTextEditor(updateStatusBar));

  function runCheck(doc) {
    if (!doc || doc.languageId !== 'muss' || doc.uri.scheme !== 'file') return;
    if (!getConfig().get('checkOnSave', true)) return;
    const compiler = resolveCompiler(doc);
    const filePath = doc.uri.fsPath;
    cp.execFile(
      compiler,
      ['check', filePath],
      { windowsHide: true, timeout: 15000 },
      (err, stdout, stderr) => {
        if (!err) {
          diagnostics.set(doc.uri, []);
          return;
        }
        const combined = `${stderr || ''}\n${stdout || ''}`;
        const parsed = parseDiagnosticsOutput(combined);
        const items = parsed.map((d) => {
          const lineIdx = Math.min(d.line, Math.max(0, doc.lineCount - 1));
          const lineLen = doc.lineAt(lineIdx).text.length;
          const colStart = Math.min(d.col, lineLen);
          const colEnd = Math.max(colStart + 1, Math.min(lineLen, colStart + 12));
          const range = new vscode.Range(lineIdx, colStart, lineIdx, colEnd);
          const diag = new vscode.Diagnostic(range, d.message, vscode.DiagnosticSeverity.Error);
          diag.source = 'muss';
          return diag;
        });
        diagnostics.set(doc.uri, items);
      }
    );
  }

  context.subscriptions.push(
    vscode.workspace.onDidOpenTextDocument(runCheck),
    vscode.workspace.onDidSaveTextDocument(runCheck),
    vscode.workspace.onDidCloseTextDocument((doc) => diagnostics.delete(doc.uri))
  );

  // Check already-open Muss files on activation
  for (const doc of vscode.workspace.textDocuments) {
    runCheck(doc);
  }

  async function requireSavedDoc() {
    const editor = vscode.window.activeTextEditor;
    if (!editor || editor.document.languageId !== 'muss') {
      vscode.window.showWarningMessage('Open a .muss file first.');
      return null;
    }
    if (editor.document.isDirty) {
      await editor.document.save();
    }
    return editor.document;
  }

  context.subscriptions.push(
    vscode.commands.registerCommand('muss.run', async () => {
      const doc = await requireSavedDoc();
      if (!doc) return;
      runInTerminal('Muss Run', resolveCompiler(doc), ['run', doc.uri.fsPath]);
    }),
    vscode.commands.registerCommand('muss.runOverboost', async () => {
      const doc = await requireSavedDoc();
      if (!doc) return;
      const jobs = getConfig().get('jobs', 0);
      const args = ['run', doc.uri.fsPath, '--overboost', '--report'];
      if (jobs > 0) args.push('-j', String(jobs));
      runInTerminal('Muss Overboost', resolveCompiler(doc), args);
    }),
    vscode.commands.registerCommand('muss.build', async () => {
      const doc = await requireSavedDoc();
      if (!doc) return;
      const cfg = getConfig();
      const jobs = cfg.get('jobs', 0);
      const args = ['build', doc.uri.fsPath, ...boostFlags(cfg.get('defaultBoost', 'overboost')), '--report'];
      if (jobs > 0) args.push('-j', String(jobs));
      runInTerminal('Muss Build', resolveCompiler(doc), args);
    }),
    vscode.commands.registerCommand('muss.bench', async () => {
      const doc = await requireSavedDoc();
      if (!doc) return;
      runInTerminal('Muss Bench', resolveCompiler(doc), ['bench', doc.uri.fsPath]);
    }),
    vscode.commands.registerCommand('muss.check', async () => {
      const doc = await requireSavedDoc();
      if (!doc) return;
      runCheck(doc);
      runInTerminal('Muss Check', resolveCompiler(doc), ['check', doc.uri.fsPath]);
    }),
    vscode.commands.registerCommand('muss.emitIr', async () => {
      const doc = await requireSavedDoc();
      if (!doc) return;
      const compiler = resolveCompiler(doc);
      cp.execFile(
        compiler,
        ['emit-ir', doc.uri.fsPath, '--overboost'],
        { windowsHide: true, maxBuffer: 16 * 1024 * 1024, timeout: 20000 },
        async (err, stdout, stderr) => {
          if (err) {
            vscode.window.showErrorMessage(`Muss emit-ir failed: ${stderr || err.message}`);
            return;
          }
          const irDoc = await vscode.workspace.openTextDocument({
            content: stdout,
            language: 'llvm'
          });
          await vscode.window.showTextDocument(irDoc, vscode.ViewColumn.Beside, true);
        }
      );
    }),
    vscode.commands.registerCommand('muss.emitC', async () => {
      const doc = await requireSavedDoc();
      if (!doc) return;
      const compiler = resolveCompiler(doc);
      cp.execFile(
        compiler,
        ['emit-c', doc.uri.fsPath, '--overboost'],
        { windowsHide: true, maxBuffer: 16 * 1024 * 1024, timeout: 20000 },
        async (err, stdout, stderr) => {
          if (err) {
            vscode.window.showErrorMessage(`Muss emit-c failed: ${stderr || err.message}`);
            return;
          }
          const cDoc = await vscode.workspace.openTextDocument({
            content: stdout,
            language: 'c'
          });
          await vscode.window.showTextDocument(cDoc, vscode.ViewColumn.Beside, true);
        }
      );
    })
  );

  // IntelliSense completions
  const completionProvider = vscode.languages.registerCompletionItemProvider(
    'muss',
    {
      provideCompletionItems(doc, pos) {
        const prefix = doc.lineAt(pos.line).text.slice(0, pos.character);

        // Module member completion: `math.`, `boost.`, etc.
        const modMatch = /\b([a-z]+)\.\s*$/.exec(prefix);
        if (modMatch && STDLIB_DOCS[modMatch[1]]) {
          const modName = modMatch[1];
          const entries = STDLIB_DOCS[modName];
          return Object.entries(entries).map(([name, info]) => {
            const isConst = info.sig.startsWith('const ');
            const item = new vscode.CompletionItem(
              name,
              isConst ? vscode.CompletionItemKind.Constant : vscode.CompletionItemKind.Function
            );
            item.detail = info.sig;
            item.documentation = new vscode.MarkdownString(info.doc);
            if (info.snippet) {
              item.insertText = new vscode.SnippetString(info.snippet);
            }
            return item;
          });
        }

        // Decorator & intrinsic completion on `@`
        if (/@[A-Za-z_]*$/.test(prefix)) {
          return AT_ITEMS.map((entry) => {
            const item = new vscode.CompletionItem(
              entry.name,
              entry.kind === 'Decorator'
                ? vscode.CompletionItemKind.Keyword
                : vscode.CompletionItemKind.Function
            );
            item.detail = `${entry.kind} (@${entry.name})`;
            item.documentation = new vscode.MarkdownString(entry.doc);
            item.insertText = new vscode.SnippetString(entry.snippet);
            return item;
          });
        }

        // General completion: stdlib modules + document symbols
        const items = [];
        for (const modName of Object.keys(STDLIB_DOCS)) {
          const item = new vscode.CompletionItem(modName, vscode.CompletionItemKind.Module);
          item.detail = `stdlib module '${modName}'`;
          items.push(item);
        }
        const seen = new Set();
        const text = doc.getText();
        const symRe = /^(?:meta\s+)?(?:fn|struct|const)\s+([A-Za-z_][A-Za-z0-9_]*)/gm;
        let m;
        while ((m = symRe.exec(text)) !== null) {
          if (seen.has(m[1])) continue;
          seen.add(m[1]);
          items.push(new vscode.CompletionItem(m[1], vscode.CompletionItemKind.Function));
        }
        return items;
      }
    },
    '.',
    '@'
  );

  // Hover docs
  const hoverProvider = vscode.languages.registerHoverProvider('muss', {
    provideHover(doc, pos) {
      const line = doc.lineAt(pos.line).text;

      // Check module.member
      const modRange = doc.getWordRangeAtPosition(pos, /[a-z]+\.[A-Za-z_][A-Za-z0-9_]*/);
      if (modRange) {
        const token = doc.getText(modRange);
        const [mod, member] = token.split('.');
        if (STDLIB_DOCS[mod] && STDLIB_DOCS[mod][member]) {
          const info = STDLIB_DOCS[mod][member];
          const md = new vscode.MarkdownString();
          md.appendCodeblock(`${mod}.${info.sig}`, 'muss');
          md.appendMarkdown(info.doc);
          return new vscode.Hover(md, modRange);
        }
      }

      // Check @decorator / @intrinsic
      const atRange = doc.getWordRangeAtPosition(pos, /@[A-Za-z_][A-Za-z0-9_]*/);
      if (atRange) {
        const name = doc.getText(atRange).slice(1);
        const found = AT_ITEMS.find((x) => x.name === name);
        if (found) {
          const md = new vscode.MarkdownString();
          md.appendCodeblock(`@${found.name} (${found.kind})`, 'muss');
          md.appendMarkdown(found.doc);
          return new vscode.Hover(md, atRange);
        }
      }

      // Keywords / builtins
      const wordRange = doc.getWordRangeAtPosition(pos, /[A-Za-z_][A-Za-z0-9_]*/);
      if (wordRange) {
        const word = doc.getText(wordRange);
        if (KEYWORD_DOCS[word]) {
          const md = new vscode.MarkdownString(KEYWORD_DOCS[word]);
          return new vscode.Hover(md, wordRange);
        }
      }
      void line;
      return null;
    }
  });

  // Outline / Document symbols
  const symbolProvider = vscode.languages.registerDocumentSymbolProvider('muss', {
    provideDocumentSymbols(doc) {
      return collectDocumentSymbols(doc);
    }
  });

  // Go to Definition (same file)
  const defProvider = vscode.languages.registerDefinitionProvider('muss', {
    provideDefinition(doc, pos) {
      const range = doc.getWordRangeAtPosition(pos, /[A-Za-z_][A-Za-z0-9_]*/);
      if (!range) return null;
      const word = doc.getText(range);
      const lines = doc.getText().split(/\r?\n/);
      const defRe = new RegExp(`^\\s*(?:meta\\s+)?(?:fn|struct|const)\\s+${word}\\b`);
      for (let i = 0; i < lines.length; i++) {
        if (defRe.test(lines[i])) {
          const col = lines[i].indexOf(word);
          return new vscode.Location(doc.uri, new vscode.Position(i, Math.max(0, col)));
        }
      }
      return null;
    }
  });

  context.subscriptions.push(completionProvider, hoverProvider, symbolProvider, defProvider);
}

function deactivate() {}

module.exports = { activate, deactivate, parseDiagnosticsOutput };
