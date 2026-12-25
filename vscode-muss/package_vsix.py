"""Package vscode-muss into a standard VS Code .vsix archive with zero external deps."""

import json
import zipfile
from pathlib import Path

EXT_DIR = Path(__file__).resolve().parent
PKG = json.loads((EXT_DIR / "package.json").read_text(encoding="utf-8"))

NAME = PKG["name"]
PUBLISHER = PKG["publisher"]
VERSION = PKG["version"]
DISPLAY = PKG["displayName"]
DESC = PKG["description"]
OUT_VSIX = EXT_DIR / f"{NAME}-{VERSION}.vsix"

CONTENT_TYPES = """<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension=".json" ContentType="application/json"/>
  <Default Extension=".js" ContentType="application/javascript"/>
  <Default Extension=".md" ContentType="text/markdown"/>
  <Default Extension=".png" ContentType="image/png"/>
  <Default Extension=".svg" ContentType="image/svg+xml"/>
  <Default Extension=".vsixmanifest" ContentType="text/xml"/>
</Types>
"""

MANIFEST = f"""<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011" xmlns:d="http://schemas.microsoft.com/developer/vsx-schema-design/2011">
  <Metadata>
    <Identity Language="en-US" Id="{NAME}" Version="{VERSION}" Publisher="{PUBLISHER}"/>
    <DisplayName>{DISPLAY}</DisplayName>
    <Description xml:space="preserve">{DESC}</Description>
    <Tags>muss,meta,overboost,pythonic,compiler</Tags>
    <Categories>Programming Languages,Snippets,Linters</Categories>
    <Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="{PKG['engines']['vscode']}"/>
      <Property Id="Microsoft.VisualStudio.Code.ExtensionDependencies" Value=""/>
      <Property Id="Microsoft.VisualStudio.Code.ExtensionPack" Value=""/>
      <Property Id="Microsoft.VisualStudio.Code.LocalizedLanguages" Value=""/>
    </Properties>
    <Icon>extension/images/icon.png</Icon>
  </Metadata>
  <Installation>
    <InstallationTarget Id="Microsoft.VisualStudio.Code"/>
  </Installation>
  <Dependencies/>
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/>
    <Asset Type="Microsoft.VisualStudio.Services.Content.Details" Path="extension/README.md" Addressable="true"/>
    <Asset Type="Microsoft.VisualStudio.Services.Icons.Default" Path="extension/images/icon.png" Addressable="true"/>
  </Assets>
</PackageManifest>
"""

EXCLUDE_SUFFIXES = {".py", ".ps1", ".vsix"}


def main():
    if OUT_VSIX.exists():
        OUT_VSIX.unlink()

    with zipfile.ZipFile(OUT_VSIX, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", CONTENT_TYPES)
        zf.writestr("extension.vsixmanifest", MANIFEST)
        for path in sorted(EXT_DIR.rglob("*")):
            if not path.is_file():
                continue
            if path.suffix.lower() in EXCLUDE_SUFFIXES:
                continue
            rel = path.relative_to(EXT_DIR).as_posix()
            zf.write(path, arcname=f"extension/{rel}")

    print(f"Packaged: {OUT_VSIX} ({OUT_VSIX.stat().st_size} bytes)")
    with zipfile.ZipFile(OUT_VSIX, "r") as zf:
        for info in zf.infolist():
            print(f"  {info.filename} ({info.file_size} B)")


if __name__ == "__main__":
    main()
