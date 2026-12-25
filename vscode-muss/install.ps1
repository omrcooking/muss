$ErrorActionPreference = "Stop"
$vsix = Join-Path $PSScriptRoot "muss-lang-0.5.0.vsix"
if (-not (Test-Path $vsix)) {
    Write-Host "VSIX not found, packaging first..."
    python (Join-Path $PSScriptRoot "package_vsix.py")
}
code --install-extension $vsix --force
Write-Host "Muss VS Code extension installed! Open any .muss file in VS Code to get started."
