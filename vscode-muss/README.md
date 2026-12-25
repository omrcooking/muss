# Muss Language Support for VS Code

Official VS Code extension for the **Muss** programming language (`.muss`).

## Features
- **Syntax Highlighting** — full TextMate grammar covering Pythonic blocks, f-string interpolation, `meta`, `overboost:`, decorators, intrinsics, types, and stdlib modules
- **Live Diagnostics** — runs `muss check` on open & save and underlines errors inline
- **IntelliSense & Hover Docs** — completions on `.` (all stdlib modules including `boost`), `@` (all decorators & intrinsics), and hover documentation
- **Outline & Go to Definition** — `Ctrl+Shift+O` and `F12` for `struct`, `fn`, `meta fn`, `meta const`, and methods
- **One-Click Commands** — Run, Run with OVERBOOST (`-O!`), Build, 3-Way Bench, Check, and Side-by-Side Generated C11 Preview
- **Snippets** — `fn`, `mfn`, `obfn`, `ob`, `par`, `struct`, `memo`, `match`, `mwhen`, `forr`, `bench`

## Install
Run the included installer script from the repository root:

```powershell
.\vscode-muss\install.ps1
```

Or install the `.vsix` manually:

```powershell
code --install-extension .\vscode-muss\muss-lang-0.2.0.vsix --force
```
