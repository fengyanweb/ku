---
title: 'Kurulum ve indirme'
description: 'Kurulum ve indirme · Ku 0.0.22'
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

## 1. Ku’yu indirin

| Sistem  | İndir                                                                                                 | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>Diğer indirmeler ve sağlama toplamları</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. Çıkarın ve çalıştırın

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

**Paketin tamamını** boş bir klasöre, örneğin kullanıcı klasörünüzdeki `ku` klasörüne çıkarın. Tüm dosyaları bir arada tutun; yalnızca çalıştırılabilir dosyayı taşımayın. Bu klasörde bir terminal açın.

macOS / Linux:

```sh
./ku --version
```

Windows PowerShell:

```powershell
.\ku.exe --version
```

Çıktıda `ku 0.0.22` görünmelidir. Artık `.ku` dosyalarını çalıştırıp denetleyebilirsiniz; bu işlemler için Rust kurulumu gerekmez.

<details>
<summary>İsteğe bağlı: ku’yu her klasörden kullanın</summary>

Paketi `~/ku` dizinine çıkardıysanız kabuğunuzun başlangıç dosyasına, örneğin `~/.zshrc` veya `~/.bashrc` dosyasına şu satırı ekleyin:

```sh
export PATH="$HOME/ku:$PATH"
```

Windows’ta «Hesabınız için ortam değişkenlerini düzenleyin» seçeneğini açın, kullanıcı `Path` değişkenini düzenleyin ve çıkardığınız klasörün tam yolunu, örneğin `%USERPROFILE%\ku`, ekleyin. Mevcut girdileri koruyun.

Yeni bir terminal açıp `ku --version` komutunu çalıştırın.

</details>

## 3. VS Code eklentisini kurun

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

Ku `PATH` içinde değilse `ku.executablePath` ayarını `ku` dosyasının (Windows’ta `ku.exe`) tam yoluna ayarlayın.

<details>
<summary>Kendi Ku programlarınızı derleyin</summary>

`ku run` ve `ku check` Rust gerektirmez. `ku build --backend runner`, sistem bağlayıcısını ve kurulu SDK’da kayıtlı kimlikle tam eşleşen Rust derleyicisini gerektirir; v0.0.22 paketleri **Rust 1.99.1** kullanır. `ku build --backend c`, hedef platformun C derleyicisini ve bağlayıcısını gerektirir. Yerel veritabanı programları ayrıca pakette bulunmayan uyumlu istemci kitaplıklarına ihtiyaç duyar.

</details>

<details>
<summary>Kaldırma</summary>

Oluşturduğunuz kaynak dosyaları ve yapılandırmaları koruyun; ardından çıkardığınız klasörü, eklediğiniz `PATH` girdisini ve VS Code eklentisini kaldırın.

</details>

[Sonraki adım: ilk programınızı çalıştırın](/tr/docs/getting-started/)
