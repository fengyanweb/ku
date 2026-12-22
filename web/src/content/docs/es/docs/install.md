---
title: 'Instalación y descargas'
description: 'Instalación y descargas · Ku 0.0.22'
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

## 1. Descargar Ku

| Sistema | Descargar                                                                                             | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>Otras descargas y sumas de verificación</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. Extraer y ejecutar

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

Extrae el **paquete completo** en una carpeta vacía, por ejemplo `ku` dentro de tu carpeta de usuario. Conserva todos los archivos juntos; no muevas solo el ejecutable. Abre una terminal en esa carpeta.

macOS / Linux:

```sh
./ku --version
```

Windows PowerShell:

```powershell
.\ku.exe --version
```

Debe aparecer `ku 0.0.22`. Ya puedes ejecutar y comprobar archivos `.ku`; estas operaciones no requieren instalar Rust.

<details>
<summary>Opcional: usar ku desde cualquier carpeta</summary>

Si extrajiste el paquete en `~/ku`, añade esta línea al archivo de inicio de tu shell, como `~/.zshrc` o `~/.bashrc`:

```sh
export PATH="$HOME/ku:$PATH"
```

En Windows, abre «Editar las variables de entorno de esta cuenta», edita el `Path` del usuario y añade la ruta completa de la carpeta extraída, por ejemplo `%USERPROFILE%\ku`. Conserva las entradas existentes.

Abre una terminal nueva y ejecuta `ku --version`.

</details>

## 3. Instalar la extensión de VS Code

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

Si Ku no está en `PATH`, establece `ku.executablePath` en la ruta completa de `ku` (`ku.exe` en Windows).

<details>
<summary>Compilar tus propios programas Ku</summary>

`ku run` y `ku check` no requieren Rust. `ku build --backend runner` necesita un enlazador del sistema y la identidad exacta del compilador Rust registrada por el SDK instalado; los paquetes v0.0.22 usan **Rust 1.99.1**. `ku build --backend c` necesita un compilador C y un enlazador para el destino. Los programas nativos de base de datos también necesitan bibliotecas cliente compatibles, que no se incluyen.

</details>

<details>
<summary>Desinstalar</summary>

Guarda los archivos fuente y la configuración que hayas creado. Después, elimina la carpeta extraída, la entrada de `PATH` que añadiste y la extensión de VS Code.

</details>

[Siguiente: ejecutar tu primer programa](/es/docs/getting-started/)
