---
title: 'Installation und Downloads'
description: 'Installation und Downloads · Ku 0.0.22'
kuVersion: '0.0.22'
verifiedAt: '2026-12-22'
sources:
  [
    'Cargo.toml',
    'docs/v0.0.22.md',
    'docs/history.md',
    '.github/scripts/export-release.py',
  ]
---

## 1. Ku herunterladen

| System  | Download                                                                                              | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>Weitere Downloads und Prüfsummen</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. Entpacken und starten

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

Entpacken Sie das **gesamte Paket** in einen leeren Ordner, zum Beispiel `ku` in Ihrem Benutzerverzeichnis. Lassen Sie alle Dateien zusammen; verschieben Sie nicht nur die ausführbare Datei. Öffnen Sie ein Terminal in diesem Ordner.

macOS / Linux:

```sh
./ku --version
```

Windows PowerShell:

```powershell
.\ku.exe --version
```

Die Ausgabe sollte `ku 0.0.22` sein. Sie können jetzt `.ku`-Dateien ausführen und prüfen. Dafür müssen Sie Rust nicht installieren.

<details>
<summary>Optional: ku aus jedem Ordner aufrufen</summary>

Wenn Sie nach `~/ku` entpackt haben, ergänzen Sie diese Zeile in der Startdatei Ihrer Shell, etwa `~/.zshrc` oder `~/.bashrc`:

```sh
export PATH="$HOME/ku:$PATH"
```

Öffnen Sie unter Windows „Umgebungsvariablen für dieses Konto bearbeiten“, bearbeiten Sie den Benutzerwert `Path` und ergänzen Sie den vollständigen Pfad des entpackten Ordners, etwa `%USERPROFILE%\ku`. Behalten Sie vorhandene Einträge bei.

Öffnen Sie ein neues Terminal und führen Sie `ku --version` aus.

</details>

## 3. VS-Code-Erweiterung installieren

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

Falls Ku nicht im `PATH` liegt, setzen Sie `ku.executablePath` auf den vollständigen Pfad zu `ku` beziehungsweise `ku.exe` unter Windows.

<details>
<summary>Eigene Ku-Programme kompilieren</summary>

`ku run` und `ku check` benötigen kein Rust. `ku build --backend runner` benötigt einen System-Linker und die exakte Rust-Compiler-Identität aus dem installierten SDK; v0.0.22-Pakete verwenden **Rust 1.99.1**. `ku build --backend c` benötigt C-Compiler und Linker der Zielplattform. Native Datenbankprogramme benötigen zusätzlich passende, nicht mitgelieferte Clientbibliotheken.

</details>

<details>
<summary>Deinstallieren</summary>

Sichern Sie eigene Quelldateien und Einstellungen. Entfernen Sie dann den entpackten Ordner, Ihren ergänzten `PATH`-Eintrag und die VS-Code-Erweiterung.

</details>

[Weiter: Ihr erstes Programm ausführen](/de/docs/getting-started/)
