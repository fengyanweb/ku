---
title: 'Instalacja i pobieranie'
description: 'Instalacja i pobieranie · Ku 0.0.22'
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

## 1. Pobierz Ku

| System  | Pobierz                                                                                               | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>Inne pliki i sumy kontrolne</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. Rozpakuj i uruchom

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

Rozpakuj **cały pakiet** do pustego folderu, na przykład `ku` w swoim folderze użytkownika. Zachowaj wszystkie pliki razem; nie przenoś samego pliku wykonywalnego. Otwórz terminal w tym folderze.

macOS / Linux:

```sh
./ku --version
```

Windows PowerShell:

```powershell
.\ku.exe --version
```

Powinien pojawić się napis `ku 0.0.22`. Możesz już uruchamiać i sprawdzać pliki `.ku`; te operacje nie wymagają instalacji Rust.

<details>
<summary>Opcjonalnie: używaj ku z dowolnego folderu</summary>

Jeśli pakiet rozpakowano do `~/ku`, dodaj tę linię do pliku startowego powłoki, na przykład `~/.zshrc` lub `~/.bashrc`:

```sh
export PATH="$HOME/ku:$PATH"
```

W Windows otwórz „Edytuj zmienne środowiskowe dla konta”, zmodyfikuj zmienną użytkownika `Path` i dodaj pełną ścieżkę rozpakowanego folderu, na przykład `%USERPROFILE%\ku`. Zachowaj istniejące wpisy.

Otwórz nowy terminal i uruchom `ku --version`.

</details>

## 3. Zainstaluj rozszerzenie VS Code

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

Jeśli Ku nie znajduje się w `PATH`, ustaw `ku.executablePath` na pełną ścieżkę do `ku` (`ku.exe` w Windows).

<details>
<summary>Kompilowanie własnych programów Ku</summary>

`ku run` i `ku check` nie wymagają Rust. `ku build --backend runner` wymaga linkera systemowego oraz dokładnej tożsamości kompilatora Rust zapisanej w zainstalowanym SDK; pakiety v0.0.22 używają **Rust 1.99.1**. `ku build --backend c` wymaga kompilatora C i linkera dla platformy docelowej. Natywne programy bazodanowe wymagają też odpowiednich bibliotek klienckich, których pakiet nie zawiera.

</details>

<details>
<summary>Odinstalowanie</summary>

Zachowaj własne pliki źródłowe i konfigurację, a następnie usuń rozpakowany folder, dodany wpis `PATH` oraz rozszerzenie VS Code.

</details>

[Dalej: uruchom pierwszy program](/pl/docs/getting-started/)
