---
title: 'インストールとダウンロード'
description: 'インストールとダウンロード · Ku 0.0.22'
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

## 1. Ku をダウンロード

| システム | ダウンロード                                                                                          | JSON                                                                                      |
| -------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS    | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux    | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows  | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>その他のダウンロードとチェックサム</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. 展開して実行

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

**パッケージ全体**を空のフォルダーに展開します。たとえば、ホームフォルダー内の `ku` を使用できます。展開したファイルはすべて一緒に置き、実行ファイルだけを移動しないでください。そのフォルダーでターミナルを開きます。

macOS / Linux：

```sh
./ku --version
```

Windows PowerShell：

```powershell
.\ku.exe --version
```

`ku 0.0.22` と表示されれば準備完了です。`.ku` ファイルの実行とチェックには、Rust のインストールは必要ありません。

<details>
<summary>任意：どのフォルダーからでも ku を使う</summary>

`~/ku` に展開した場合、シェルの起動ファイル（`~/.zshrc` や `~/.bashrc` など）に次の行を追加します：

```sh
export PATH="$HOME/ku:$PATH"
```

Windows では「アカウントの環境変数を編集」を開き、ユーザーの `Path` に展開先フォルダーの完全なパス（例：`%USERPROFILE%\ku`）を追加します。既存の項目は残してください。

新しいターミナルを開き、`ku --version` を実行します。

</details>

## 3. VS Code 拡張機能をインストール

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

Ku を `PATH` に追加しない場合は、`ku.executablePath` に `ku`（Windows では `ku.exe`）の完全なパスを設定します。

<details>
<summary>自分の Ku プログラムをコンパイルする</summary>

`ku run` と `ku check` に Rust は不要です。`ku build --backend runner` にはシステムリンカーと、インストール済み SDK に記録されたものと完全に一致する Rust コンパイラーが必要です。v0.0.22 パッケージは **Rust 1.99.1** を使用します。`ku build --backend c` には対象プラットフォームの C コンパイラーとリンカーが必要です。ネイティブのデータベースプログラムには、同梱されていない対応クライアントライブラリーも必要です。

</details>

<details>
<summary>アンインストール</summary>

自分で作成したソースや設定を保存してから、展開先フォルダー、追加した `PATH` の項目、VS Code 拡張機能を削除します。

</details>

[次のステップ：最初のプログラムを実行](/ja/docs/getting-started/)
