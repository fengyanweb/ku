---
title: 'Instalare și descărcare'
description: 'Instalare și descărcare · Ku 0.0.22'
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

## 1. Descarcă Ku

| Sistem  | Descarcă                                                                                              | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>Alte descărcări și sume de control</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. Extrage și rulează

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

Extrage **întregul pachet** într-un dosar gol, de exemplu `ku` în dosarul tău de utilizator. Păstrează toate fișierele împreună; nu muta doar executabilul. Deschide un terminal în acel dosar.

macOS / Linux:

```sh
./ku --version
```

Windows PowerShell:

```powershell
.\ku.exe --version
```

Ar trebui să apară `ku 0.0.22`. Acum poți rula și verifica fișiere `.ku`; aceste operații nu necesită instalarea Rust.

<details>
<summary>Opțional: folosește ku din orice dosar</summary>

Dacă ai extras în `~/ku`, adaugă această linie în fișierul de inițializare al shell-ului, precum `~/.zshrc` sau `~/.bashrc`:

```sh
export PATH="$HOME/ku:$PATH"
```

În Windows, deschide «Editați variabilele de mediu pentru cont», editează `Path` al utilizatorului și adaugă calea completă a dosarului extras, de exemplu `%USERPROFILE%\ku`. Păstrează intrările existente.

Deschide un terminal nou și rulează `ku --version`.

</details>

## 3. Instalează extensia VS Code

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

Dacă Ku nu este în `PATH`, setează `ku.executablePath` la calea completă către `ku` (`ku.exe` în Windows).

<details>
<summary>Compilarea propriilor programe Ku</summary>

`ku run` și `ku check` nu necesită Rust. `ku build --backend runner` necesită un linker de sistem și identitatea exactă a compilatorului Rust înregistrată în SDK-ul instalat; pachetele v0.0.22 folosesc **Rust 1.99.1**. `ku build --backend c` necesită un compilator C și un linker pentru platforma țintă. Programele native pentru baze de date necesită și bibliotecile client corespunzătoare, care nu sunt incluse.

</details>

<details>
<summary>Dezinstalare</summary>

Păstrează sursele și configurațiile create de tine, apoi șterge dosarul extras, intrarea adăugată în `PATH` și extensia VS Code.

</details>

[În continuare: rulează primul program](/ro/docs/getting-started/)
