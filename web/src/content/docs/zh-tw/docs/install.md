---
title: 安裝與下載
description: '安裝與下載 · Ku 0.0.22'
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

## 1. 下載 Ku

| 系統    | 下載                                                                                                  | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>其他下載與檔案校驗</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. 解壓縮並執行

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

將**整個套件**解壓縮到空資料夾，例如使用者目錄下的 `ku` 資料夾。保留解壓縮後的所有檔案，不要只移動執行檔。在該資料夾開啟終端機。

macOS / Linux：

```sh
./ku --version
```

Windows PowerShell：

```powershell
.\ku.exe --version
```

顯示 `ku 0.0.22` 即可。現在就能執行和檢查 `.ku` 檔案，這兩項操作不需要安裝 Rust。

<details>
<summary>選用：在任何目錄使用 ku</summary>

如果解壓縮至 `~/ku`，在所用 shell 的啟動檔（如 `~/.zshrc` 或 `~/.bashrc`）加入這一行：

```sh
export PATH="$HOME/ku:$PATH"
```

Windows 開啟「編輯帳戶的環境變數」，編輯使用者 `Path`，新增解壓縮資料夾的完整路徑，例如 `%USERPROFILE%\ku`。保留原有項目。

重新開啟終端機，執行 `ku --version` 確認。

</details>

## 3. 安裝 VS Code 擴充功能

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

若未設定 `PATH`，將 `ku.executablePath` 設為 `ku`（Windows 為 `ku.exe`）的完整路徑。

<details>
<summary>編譯自己的 Ku 程式</summary>

`ku run` 和 `ku check` 不需要 Rust。`ku build --backend runner` 需要系統連結器，以及與套件 SDK 記錄完全相符的 Rust 編譯器；v0.0.22 發行套件使用 **Rust 1.99.1**。`ku build --backend c` 需要目標平台的 C 編譯器和連結器。原生資料庫程式還需要相符的資料庫用戶端函式庫，套件不包含這些函式庫。

</details>

<details>
<summary>解除安裝</summary>

先保留自行建立的原始碼和設定，再刪除解壓縮資料夾、自己新增的 `PATH` 項目，並在 VS Code 解除安裝擴充功能。

</details>

[下一步：執行第一個程式](/zh-tw/docs/getting-started/)
