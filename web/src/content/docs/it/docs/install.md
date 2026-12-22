---
title: 'Installazione e download'
description: 'Installazione e download · Ku 0.0.22'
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

## 1. Scaricare Ku

| Sistema | Scarica                                                                                               | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>Altri download e somme di controllo</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. Estrarre ed eseguire

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

Estrai il **pacchetto completo** in una cartella vuota, ad esempio `ku` nella cartella utente. Mantieni insieme tutti i file; non spostare soltanto l’eseguibile. Apri un terminale in questa cartella.

macOS / Linux:

```sh
./ku --version
```

Windows PowerShell:

```powershell
.\ku.exe --version
```

Dovrebbe apparire `ku 0.0.22`. Puoi già eseguire e controllare i file `.ku`; queste operazioni non richiedono Rust.

<details>
<summary>Facoltativo: usare ku da qualsiasi cartella</summary>

Se hai estratto in `~/ku`, aggiungi questa riga al file di avvio della tua shell, ad esempio `~/.zshrc` o `~/.bashrc`:

```sh
export PATH="$HOME/ku:$PATH"
```

In Windows, apri «Modifica le variabili di ambiente per l’account», modifica il `Path` dell’utente e aggiungi il percorso completo della cartella estratta, ad esempio `%USERPROFILE%\ku`. Conserva le voci esistenti.

Apri un nuovo terminale ed esegui `ku --version`.

</details>

## 3. Installare l’estensione per VS Code

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

Se Ku non è nel `PATH`, imposta `ku.executablePath` sul percorso completo di `ku` (`ku.exe` in Windows).

<details>
<summary>Compilare i propri programmi Ku</summary>

`ku run` e `ku check` non richiedono Rust. `ku build --backend runner` richiede un linker di sistema e l’esatta identità del compilatore Rust registrata nell’SDK installato; i pacchetti v0.0.22 usano **Rust 1.99.1**. `ku build --backend c` richiede un compilatore C e un linker per la destinazione. I programmi nativi per database richiedono anche le librerie client corrispondenti, non incluse nel pacchetto.

</details>

<details>
<summary>Disinstallare</summary>

Conserva i sorgenti e le configurazioni che hai creato, poi elimina la cartella estratta, la voce aggiunta al `PATH` e l’estensione per VS Code.

</details>

[Prossimo passo: eseguire il primo programma](/it/docs/getting-started/)
