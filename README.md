<p align="center">
  <img src="assets/muss-logo.svg" width="128" alt="Muss Logo" />
</p>

# Muss Programlama Dili (v0.5.0)

**Muss**, Python benzeri sade ve okunabilir söz dizimine sahip, **doğrudan native LLVM 19 IR backend'i** (`opt` → `llc` → `lld`, **C üretmeden `.exe`**), **`gus` proje/derleme sistemi** (`Gus.toml`), **Windows / macOS / Linux uyumlu standart kütüphanesi**, **compile-time metaprogramming** ve çok katmanlı **Overboost** optimizasyon motoruna sahip native bir programlama dilidir.

## VS Code Eklentisi

`vscode-muss/` altında hazır, sıfır bağımlılıklı VS Code eklentisi bulunur (syntax highlighting, anlık `muss check` hataları, stdlib/decorator IntelliSense, hover dokümantasyonu, snippet'ler, tek tıkla Overboost Run/Bench/Build, `Gus.toml` tanıma ve yan yana **LLVM IR** / C11 önizleme):

```powershell
.\vscode-muss\install.ps1
# veya doğrudan VSIX:
code --install-extension .\vscode-muss\muss-lang-0.5.0.vsix --force
```

## Hızlı Başlangıç

```powershell
cargo build --release
.\target\release\muss.exe run examples\hello.muss
.\target\release\muss.exe emit-ir examples\hello.muss
.\target\release\muss.exe run examples\overboost_extreme.muss --overboost --shards=4 --report
.\target\release\muss.exe bench examples\overboost_extreme.muss
.\target\release\muss.exe build examples\ --overboost --report
```

## `gus` — Muss Build & Proje Sistemi

`gus` ([src/gus.rs](src/gus.rs), `Gus.toml`), sıfır harici bağımlılıklı artımlı (cached) derleme ve proje yöneticisidir:

```powershell
.\target\release\gus.exe new myapp
cd myapp
..\target\release\gus.exe build --overboost --report
..\target\release\gus.exe run --release
..\target\release\gus.exe test
..\target\release\gus.exe emit-ir --overboost
..\target\release\gus.exe info
..\target\release\gus.exe task hello
..\target\release\gus.exe clean
```

Öne çıkan `gus` özellikleri:
- **`Gus.toml`** manifesti: `[package]`, `[build]`, `[profiles.<ad>]`, `[[bin]]`, `[dependencies]` (yerel yol bağımlılıkları), `[scripts]`
- **Artımlı derleme önbelleği (`.gus/cache.tsv`)**: `Gus.toml`, giriş dosyası ve geçişli tüm `use` bağımlılıklarını FNV-1a 64-bit ile parmak izler; değişmeyen hedefleri yeniden derlemez.
- **Paralel test çalıştırıcı**: `gus test` altındaki `tests/*.muss` dosyalarını çok çekirdekli olarak LLVM ile derleyip çalıştırır.

## MACC — Muss Advanced Code Checker (`macc.exe`)

**MACC** ([src/macc.rs](src/macc.rs), [src/bin/macc.rs](src/bin/macc.rs)), tüm `muss build` / `muss run` / `gus build` derlemelerinde **zorunlu güvenlik kapısı** olarak çalışan statik bellek ve doğruluk denetleyicisidir. Hata varsa kod derlenmez (`--strict` ile uyarılar da derlemeyi durdurur):

- **Bellek & UB**: `MACC-E001` (sınır dışı indeks / overboost negatif indeks), `E002` (`none` deref), `E003` (boş listede `.pop()`/indeks), `E004` (geçersiz `@align`), `E005` (sonsuz özyineleme / stack overflow), `E007` (tanımsız shift), `E014` (`@assume(false)`)
- **Aritmetik, Akış & İstisna**: `MACC-E006` (sıfıra bölme/mod), `E008` (eksik `return`), `E009` (döngü dışı `break`/`continue`), `E013` (çıkışsız `while true`), `E015` (`finally` içinde `return`)
- **Paralellik & Saflık**: `MACC-E010` (`@parallel` veri yarışı), `E011` (değişmez `self` mutasyonu), `E012` (`@pure` yan etki)
- **Uyarılar**: `MACC-W001`..`W005` (erişilemeyen kod, kendine karşılaştırma, sabit `if`, boş `except`, kullanılmayan ifade)

```powershell
.\target\release\macc.exe examples\
.\target\release\macc.exe src_dosyasi.muss --strict --json
.\target\release\macc.exe rules
```

## Muss Installer (Saf Muss + LLVM ile yazıldı)

Muss'un kendi kurucusu [installer/src/main.muss](installer/src/main.muss) **%100 Muss diliyle** yazılıp `gus` + native LLVM 19 IR backend'i ile derlenir:

```powershell
cd installer
..\target\release\gus.exe build --overboost --report
.\build\overboost\muss-installer.exe          # Etkilesimli 5 adimli Turkce sihirbaz
.\build\overboost\muss-installer.exe -y       # Sormadan varsayilanlarla kur
.\build\overboost\muss-installer.exe --dry-run
.\build\overboost\muss-installer.exe --verify
.\build\overboost\muss-installer.exe --status
.\build\overboost\muss-installer.exe --uninstall
```

## Muss Updater & GitHub Releases (`omrcooking/muss`)

[updater/src/main.muss](updater/src/main.muss) **%100 Muss diliyle** yazılmıştır; her `muss` çalıştırmasında önbellekli ve sessiz (`stderr` bildirimli, `MUSS_NO_UPDATE_CHECK=1` ile kapatılabilir) olarak `omrcooking/muss` GitHub Releases üzerinde yeni sürüm kontrol eder:

```powershell
cd updater
..\target\release\gus.exe build --overboost --report
.\build\overboost\muss-updater.exe --check
.\muss.exe update                                 # veya doğrudan: muss-updater.exe --update
```

`release/v0.5.0/` paketini GitHub Releases'a yüklemek için:

```powershell
$env:GITHUB_TOKEN = "ghp_..."
.\updater\build\overboost\muss-updater.exe --publish --repo=omrcooking/muss --tag=v0.5.0 --dist=release\v0.5.0
```

## CLI Komutları (`muss`)

- `muss build <dosya.muss | klasör/>... [-o <çıktı>] [--backend=llvm|c] [-j <N>] [--shards=<N>] [--boost=0|1|2|ultra] [--overboost | -O!] [--turbo] [--no-lto] [--cc=gcc|clang] [--report] [--keep-ir] [--keep-c]`
- `muss run <dosya.muss> [--backend=llvm|c] [-j <N>] [--shards=<N>] [--boost=0|1|2|ultra] [--overboost | -O!] [--turbo] [--report] [-- <argümanlar>]`
- `muss check <dosya.muss> [--overboost | --turbo]`
- `muss emit-ir <dosya.muss> [--overboost | --turbo]` *(alias: `emit-ll`)*
- `muss emit-c <dosya.muss> [--overboost | --turbo]` *(legacy C11 inceleme)*
- `muss bench <dosya.muss> [--iters=3] [--cc=gcc|clang]`
- `muss repl`

## Öne Çıkan Özellikler

### 1. Native LLVM 19 IR Backend (`src/llvm_codegen.rs`, `src/llvm_rt.rs`)
- **Varsayılan backend (`Backend::Llvm`)**: `.muss` kaynak kodundan doğrudan opaque-pointer (`ptr`) **LLVM 19 IR** üretir → `opt` (`default<O2>`/`default<O3>`) → `llc` (`-mcpu=native` Overboost, `--enable-unsafe-fp-math` Ultra) → `clang -fuse-ld=lld` ile native `.exe` / ELF / Mach-O bağlar.
- **Sıfır C kod üretimi**: Muss kodu C'ye çevrilmez; ortak stdlib/hash-map/set/OpenMP/setjmp köprüsü bir kez `libmuss_rt_<hash>_<opt>.a` statik arşivine derlenip önbelleğe alınır (strict scalar/pointer-only ABI — Win64, Linux ve macOS uyumlu).
- **Sharded Paralel LLVM Derleme**: Tek `.muss` dosyası birden fazla `.ll` parçasına (shard) bölünerek tüm CPU çekirdeklerinde paralel olarak `.o` nesne dosyasına derlenir.
- **Legacy C11 desteği**: İstenirse `--backend=c` ile eski C11 yolu da kullanılabilir.

### 2. Pythonic Syntax
- Girinti (indentation) tabanlı bloklar, `;` ve `{}` yok
- `f"Merhaba {isim}, 2+2={2+2}"` f-string interpolation
- `for i in 0..10:`, `for i in 1..=10:`, `for i in range(0, 10, 2):`, `for x in liste:`
- `match` / `case`, ternary `a if koşul else b`, `//`, `**`, negatif indeksleme & dilimleme
- Tip çıkarımı (type inference) + isteğe bağlı tip etiketleri (`x: int = 5`, `fn f(a: int) -> int:`)

### 3. Metaprogramming (Derleme Zamanı)
- `meta fn` — derleme zamanında çalışan fonksiyonlar (sonuç doğrudan binary'ye gömülür)
- `meta const` — compile-time sabitler
- `meta:` — derleme zamanı blokları
- `meta when koşul:` — koşullu kod üretimi
- `@derive(Show, Eq, Clone)` — struct metot ve eşitlik üretimi
- `@fields(Struct)`, `@field_count(Struct)`, `@type_of(expr)`, `@sizeof(Tip)`, `@cpu_cores()`
- `@assert(koşul, mesaj)`, `@log(msg)`, `@include_str(yol)`, `@env(key, default)`, `@target()`, `@overboost_enabled()`

### 4. Çok Katmanlı Overboost Motoru (`--overboost` / `-O!`, `--turbo` / `-O!!`)
- **Blok & Fonksiyon Düzeyi**: `overboost:` bloğu, `@overboost`, `@overboost(simd)`, `@overboost(parallel)`, `@pure`, `@hot`, `@inline`, `@align(64)`, `@packed`
- **Intrinsic'ler**: `@likely(koşul)`, `@unlikely(koşul)`, `@assume(koşul)`, `@prefetch(liste, indeks)` → doğrudan LLVM `@llvm.expect.i1`, `@llvm.assume`, `@llvm.prefetch.p0`
- **AST Optimizasyon Geçişleri**: sabit katlama, yerel sabit yayma, tip-güvenli güç indirgeme, döngü-dışı kod taşıma (LICM), cebirsel sadeleştirme, ölü kod temizleme, `@inline` yerleştirme, `@unroll` (`!llvm.loop.unroll.count`), `@simd` (`!llvm.loop.vectorize.enable`), Tail-Call Optimization
- **Runtime & Paralellik**: Thread-local 1MB bump arena bellek ayırıcı, 1 ve 2 argümanlı `@memo`, çok değişkenli `@parallel` / `@parallel(dynamic)` OpenMP reduction, güvenli doğrudan GEP liste erişimi

### 5. Çapraz Platform Standart Kütüphane (`stdlib` — Windows / macOS / Linux)
- **Native Modüller**: `os`, `fs`, `path`, `crypto`, `encoding`, `term`, `csv`, `json`, `time`, `math`, `str`, `io`, `sys`, `rand`, `boost`
- **Saf Muss Stdlib Paketleri (`stdlib/*.muss` — derleyiciye gömülü, her dizinden `use <modül>` ile çalışır)**: `stats`, `algo`, `collections`, `testing`, `cli`, `log`
