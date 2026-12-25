use crate::token::Span;
use crate::types::Type;

pub fn is_known_module(name: &str) -> bool {
    matches!(
        name,
        "math"
            | "str"
            | "io"
            | "fs"
            | "time"
            | "sys"
            | "rand"
            | "boost"
            | "json"
            | "path"
            | "os"
            | "crypto"
            | "encoding"
            | "term"
            | "csv"
    )
}

pub fn module_const_type(module: &str, name: &str) -> Option<Type> {
    match (module, name) {
        ("math", "PI" | "E" | "TAU" | "INF" | "NAN") => Some(Type::Float),
        _ => None,
    }
}

pub fn module_const_c(module: &str, name: &str) -> Option<&'static str> {
    match (module, name) {
        ("math", "PI") => Some("3.14159265358979323846"),
        ("math", "E") => Some("2.71828182845904523536"),
        ("math", "TAU") => Some("6.28318530717958647692"),
        ("math", "INF") => Some("INFINITY"),
        ("math", "NAN") => Some("NAN"),
        _ => None,
    }
}

pub fn resolve_builtin(name: &str, args: &[Type], sp: Span) -> Result<Option<Type>, String> {
    let t = match name {
        "print" | "eprint" | "assert" | "panic" => Type::Void,
        "len" => Type::Int,
        "str" | "chr" | "hex" | "bin" => Type::Str,
        "int" | "ord" => Type::Int,
        "float" => Type::Float,
        "bool" | "any" | "all" => Type::Bool,
        "input" => Type::Str,
        "sum" => match args.first() {
            Some(Type::List(inner)) if **inner == Type::Float => Type::Float,
            _ => Type::Int,
        },
        "sorted" | "reversed" => args
            .first()
            .cloned()
            .unwrap_or_else(|| Type::List(Box::new(Type::Int))),
        "set" => Type::Set(Box::new(Type::Unknown)),
        "abs" => {
            if args.first() == Some(&Type::Float) {
                Type::Float
            } else {
                Type::Int
            }
        }
        "min" | "max" => {
            if args.iter().any(|t| *t == Type::Float) {
                Type::Float
            } else {
                Type::Int
            }
        }
        "range" => {
            return Err(format!(
                "{}:{}: range(...) 'for i in range(...):' içinde kullanılır (liste için boost.range_list kullanın)",
                sp.line, sp.col
            ))
        }
        "enumerate" => {
            return Err(format!(
                "{}:{}: enumerate(...) 'for i, x in enumerate(...):' içinde kullanılır",
                sp.line, sp.col
            ))
        }
        _ => return Ok(None),
    };
    Ok(Some(t))
}

pub fn resolve_str_method(
    method: &str,
    _args: &[Type],
    sp: Span,
) -> Result<(Type, &'static str), String> {
    let res = match method {
        "upper" => (Type::Str, "muss_str_upper"),
        "lower" => (Type::Str, "muss_str_lower"),
        "trim" => (Type::Str, "muss_str_trim"),
        "split" => (Type::List(Box::new(Type::Str)), "muss_str_split"),
        "replace" => (Type::Str, "muss_str_replace"),
        "contains" => (Type::Bool, "muss_str_contains"),
        "starts_with" => (Type::Bool, "muss_str_starts_with"),
        "ends_with" => (Type::Bool, "muss_str_ends_with"),
        "index_of" => (Type::Int, "muss_str_index_of"),
        "slice" => (Type::Str, "muss_str_slice"),
        "repeat" => (Type::Str, "muss_str_repeat"),
        "reverse" => (Type::Str, "muss_str_reverse"),
        "len" => (Type::Int, "muss_str_len"),
        _ => {
            return Err(format!(
                "{}:{}: str üzerinde '{}' metodu yok",
                sp.line, sp.col, method
            ))
        }
    };
    Ok(res)
}

pub fn resolve_module_fn(
    module: &str,
    func: &str,
    _args: &[Type],
    sp: Span,
) -> Result<(Type, &'static str), String> {
    let res = match (module, func) {
        // math
        ("math", "sqrt") => (Type::Float, "sqrt"),
        ("math", "pow") => (Type::Float, "pow"),
        ("math", "sin") => (Type::Float, "sin"),
        ("math", "cos") => (Type::Float, "cos"),
        ("math", "tan") => (Type::Float, "tan"),
        ("math", "asin") => (Type::Float, "asin"),
        ("math", "acos") => (Type::Float, "acos"),
        ("math", "atan") => (Type::Float, "atan"),
        ("math", "atan2") => (Type::Float, "atan2"),
        ("math", "hypot") => (Type::Float, "hypot"),
        ("math", "floor") => (Type::Float, "floor"),
        ("math", "ceil") => (Type::Float, "ceil"),
        ("math", "round") => (Type::Float, "round"),
        ("math", "log") => (Type::Float, "log"),
        ("math", "log2") => (Type::Float, "log2"),
        ("math", "log10") => (Type::Float, "log10"),
        ("math", "exp") => (Type::Float, "exp"),
        ("math", "abs") => (Type::Float, "fabs"),
        ("math", "clamp") => (Type::Float, "muss_math_clamp"),
        ("math", "lerp") => (Type::Float, "muss_math_lerp"),
        ("math", "degrees") => (Type::Float, "muss_math_degrees"),
        ("math", "radians") => (Type::Float, "muss_math_radians"),
        ("math", "sign") => (Type::Float, "muss_math_sign"),
        ("math", "is_nan") => (Type::Bool, "muss_math_is_nan"),
        ("math", "is_inf") => (Type::Bool, "muss_math_is_inf"),
        ("math", "gcd") => (Type::Int, "muss_math_gcd"),
        ("math", "lcm") => (Type::Int, "muss_math_lcm"),
        ("math", "is_prime") => (Type::Bool, "muss_math_is_prime"),

        // str
        ("str", "upper") => (Type::Str, "muss_str_upper"),
        ("str", "lower") => (Type::Str, "muss_str_lower"),
        ("str", "trim") => (Type::Str, "muss_str_trim"),
        ("str", "split") => (Type::List(Box::new(Type::Str)), "muss_str_split"),
        ("str", "join") => (Type::Str, "muss_str_join"),
        ("str", "replace") => (Type::Str, "muss_str_replace"),
        ("str", "contains") => (Type::Bool, "muss_str_contains"),
        ("str", "starts_with") => (Type::Bool, "muss_str_starts_with"),
        ("str", "ends_with") => (Type::Bool, "muss_str_ends_with"),
        ("str", "index_of") => (Type::Int, "muss_str_index_of"),
        ("str", "slice") => (Type::Str, "muss_str_slice"),
        ("str", "repeat") => (Type::Str, "muss_str_repeat"),
        ("str", "reverse") => (Type::Str, "muss_str_reverse"),
        ("str", "len") => (Type::Int, "muss_str_len"),

        // io
        ("io", "read_line") => (Type::Str, "muss_io_read_line"),
        ("io", "write") => (Type::Void, "muss_io_write"),
        ("io", "writeln") => (Type::Void, "muss_io_writeln"),
        ("io", "eprintln") => (Type::Void, "muss_io_eprintln"),
        ("io", "flush") => (Type::Void, "muss_io_flush"),

        // fs
        ("fs", "read_file") => (Type::Str, "muss_fs_read_file"),
        ("fs", "write_file") => (Type::Bool, "muss_fs_write_file"),
        ("fs", "append_file") => (Type::Bool, "muss_fs_append_file"),
        ("fs", "exists") => (Type::Bool, "muss_fs_exists"),
        ("fs", "is_file") => (Type::Bool, "muss_fs_is_file"),
        ("fs", "remove_file") => (Type::Bool, "muss_fs_remove_file"),
        ("fs", "list_dir") => (Type::List(Box::new(Type::Str)), "muss_fs_list_dir"),
        ("fs", "mkdir") => (Type::Bool, "muss_fs_mkdir"),
        ("fs", "mkdir_all") => (Type::Bool, "muss_fs_mkdir_all"),
        ("fs", "rmdir") => (Type::Bool, "muss_fs_rmdir"),
        ("fs", "rename") => (Type::Bool, "muss_fs_rename"),
        ("fs", "is_dir") => (Type::Bool, "muss_fs_is_dir"),
        ("fs", "file_size") => (Type::Int, "muss_fs_file_size"),
        ("fs", "copy_file") => (Type::Bool, "muss_fs_copy_file"),
        ("fs", "read_lines") => (Type::List(Box::new(Type::Str)), "muss_fs_read_lines"),
        ("fs", "write_lines") => (Type::Bool, "muss_fs_write_lines"),

        // path
        ("path", "join") => (Type::Str, "muss_path_join"),
        ("path", "basename") => (Type::Str, "muss_path_basename"),
        ("path", "dirname") => (Type::Str, "muss_path_dirname"),
        ("path", "ext") => (Type::Str, "muss_path_ext"),
        ("path", "stem") => (Type::Str, "muss_path_stem"),
        ("path", "is_abs") => (Type::Bool, "muss_path_is_abs"),
        ("path", "normalize") => (Type::Str, "muss_path_normalize"),
        ("path", "to_posix") => (Type::Str, "muss_path_to_posix"),
        ("path", "with_ext") => (Type::Str, "muss_path_with_ext"),

        // os (cross-platform Windows / macOS / Linux)
        ("os", "name") => (Type::Str, "muss_os_name"),
        ("os", "arch") => (Type::Str, "muss_os_arch"),
        ("os", "is_windows") => (Type::Bool, "muss_os_is_windows"),
        ("os", "is_macos") => (Type::Bool, "muss_os_is_macos"),
        ("os", "is_linux") => (Type::Bool, "muss_os_is_linux"),
        ("os", "is_unix") => (Type::Bool, "muss_os_is_unix"),
        ("os", "path_sep") => (Type::Str, "muss_os_path_sep"),
        ("os", "line_ending") => (Type::Str, "muss_os_line_ending"),
        ("os", "pid") => (Type::Int, "muss_os_pid"),
        ("os", "cpu_count") => (Type::Int, "muss_os_cpu_count"),
        ("os", "cwd") => (Type::Str, "muss_os_cwd"),
        ("os", "chdir") => (Type::Bool, "muss_os_chdir"),
        ("os", "home_dir") => (Type::Str, "muss_os_home_dir"),
        ("os", "temp_dir") => (Type::Str, "muss_os_temp_dir"),
        ("os", "env") => (Type::Str, "muss_os_env"),
        ("os", "env_or") => (Type::Str, "muss_os_env_or"),
        ("os", "set_env") => (Type::Bool, "muss_os_set_env"),
        ("os", "exec") => (Type::Int, "muss_os_exec"),
        ("os", "exec_output") => (Type::Str, "muss_os_exec_output"),
        ("os", "exit") => (Type::Void, "muss_os_exit"),
        ("os", "args") => (Type::List(Box::new(Type::Str)), "muss_sys_args"),

        // crypto (pure C11)
        ("crypto", "sha256") => (Type::Str, "muss_crypto_sha256"),
        ("crypto", "crc32") => (Type::Int, "muss_crypto_crc32"),
        ("crypto", "fnv1a") => (Type::Int, "muss_crypto_fnv1a"),
        ("crypto", "uuid4") => (Type::Str, "muss_crypto_uuid4"),
        ("crypto", "random_hex") => (Type::Str, "muss_crypto_random_hex"),

        // encoding (Base64 / Hex / URL)
        ("encoding", "base64_encode") => (Type::Str, "muss_enc_base64_encode"),
        ("encoding", "base64_decode") => (Type::Str, "muss_enc_base64_decode"),
        ("encoding", "hex_encode") => (Type::Str, "muss_enc_hex_encode"),
        ("encoding", "hex_decode") => (Type::Str, "muss_enc_hex_decode"),
        ("encoding", "url_encode") => (Type::Str, "muss_enc_url_encode"),
        ("encoding", "url_decode") => (Type::Str, "muss_enc_url_decode"),

        // term (ANSI + Win VT100)
        ("term", "enable_ansi") => (Type::Bool, "muss_term_enable_ansi"),
        ("term", "is_tty") => (Type::Bool, "muss_term_is_tty"),
        ("term", "red") => (Type::Str, "muss_term_red"),
        ("term", "green") => (Type::Str, "muss_term_green"),
        ("term", "yellow") => (Type::Str, "muss_term_yellow"),
        ("term", "blue") => (Type::Str, "muss_term_blue"),
        ("term", "magenta") => (Type::Str, "muss_term_magenta"),
        ("term", "cyan") => (Type::Str, "muss_term_cyan"),
        ("term", "gray") => (Type::Str, "muss_term_gray"),
        ("term", "bold") => (Type::Str, "muss_term_bold"),
        ("term", "dim") => (Type::Str, "muss_term_dim"),
        ("term", "underline") => (Type::Str, "muss_term_underline"),
        ("term", "strip_ansi") => (Type::Str, "muss_term_strip_ansi"),

        // csv (RFC 4180)
        ("csv", "parse_line") => (Type::List(Box::new(Type::Str)), "muss_csv_parse_line"),
        ("csv", "stringify_line") => (Type::Str, "muss_csv_stringify_line"),

        // json
        ("json", "parse_map") => (
            Type::Map(Box::new(Type::Str), Box::new(Type::Str)),
            "muss_json_parse_map",
        ),
        ("json", "get") => (Type::Str, "muss_json_get"),
        ("json", "stringify_map") => (Type::Str, "muss_json_stringify_map"),
        ("json", "stringify_list_int") => (Type::Str, "muss_json_stringify_list_int"),
        ("json", "stringify_list_str") => (Type::Str, "muss_json_stringify_list_str"),
        ("json", "escape") => (Type::Str, "muss_json_escape"),
        ("json", "is_valid") => (Type::Bool, "muss_json_is_valid"),

        // time
        ("time", "now_ms") => (Type::Float, "muss_time_now_ms"),
        ("time", "now_us") => (Type::Float, "muss_time_now_us"),
        ("time", "now_ns") => (Type::Int, "muss_time_now_ns"),
        ("time", "epoch_sec") => (Type::Int, "muss_time_epoch_sec"),
        ("time", "iso_utc") => (Type::Str, "muss_time_iso_utc"),
        ("time", "format_duration") => (Type::Str, "muss_time_format_duration"),
        ("time", "sleep_ms") => (Type::Void, "muss_time_sleep_ms"),

        // sys
        ("sys", "args") => (Type::List(Box::new(Type::Str)), "muss_sys_args"),
        ("sys", "env") => (Type::Str, "muss_sys_env"),
        ("sys", "cwd") => (Type::Str, "muss_sys_cwd"),
        ("sys", "exec") => (Type::Int, "muss_sys_exec"),
        ("sys", "exit") => (Type::Void, "muss_sys_exit"),
        ("sys", "os_name") => (Type::Str, "muss_sys_os_name"),
        ("sys", "cpu_count") => (Type::Int, "muss_sys_cpu_count"),

        // rand
        ("rand", "seed") => (Type::Void, "muss_rand_seed"),
        ("rand", "int_range") => (Type::Int, "muss_rand_int_range"),
        ("rand", "float01") => (Type::Float, "muss_rand_float01"),
        ("rand", "chance") => (Type::Bool, "muss_rand_chance"),

        // boost
        ("boost", "sum_int") => (Type::Int, "muss_boost_sum_int"),
        ("boost", "sum_float") => (Type::Float, "muss_boost_sum_float"),
        ("boost", "dot") => (Type::Float, "muss_boost_dot"),
        ("boost", "scale") => (Type::List(Box::new(Type::Float)), "muss_boost_scale"),
        ("boost", "fill_int") => (Type::List(Box::new(Type::Int)), "muss_boost_fill_int"),
        ("boost", "fill_float") => (Type::List(Box::new(Type::Float)), "muss_boost_fill_float"),
        ("boost", "range_list") => (Type::List(Box::new(Type::Int)), "muss_boost_range_list"),
        ("boost", "add_vec") => (Type::List(Box::new(Type::Float)), "muss_boost_add_vec"),
        ("boost", "mul_vec") => (Type::List(Box::new(Type::Float)), "muss_boost_mul_vec"),
        ("boost", "fma_vec") => (Type::List(Box::new(Type::Float)), "muss_boost_fma_vec"),
        ("boost", "norm") => (Type::Float, "muss_boost_norm"),
        ("boost", "min_float") => (Type::Float, "muss_boost_min_float"),
        ("boost", "max_float") => (Type::Float, "muss_boost_max_float"),
        ("boost", "min_int") => (Type::Int, "muss_boost_min_int"),
        ("boost", "max_int") => (Type::Int, "muss_boost_max_int"),
        ("boost", "matmul") => (Type::List(Box::new(Type::Float)), "muss_boost_matmul"),
        ("boost", "threads") => (Type::Int, "muss_boost_threads"),

        _ => {
            return Err(format!(
                "{}:{}: Bilinmeyen modül fonksiyonu: {}.{}",
                sp.line, sp.col, module, func
            ))
        }
    };
    Ok(res)
}
