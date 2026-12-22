---
title: 'نصب و دریافت'
description: 'نصب و دریافت · Ku 0.0.22'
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

## ۱. دانلود Ku

| سیستم   | دانلود                                                                                                | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>دانلودهای دیگر و بررسی صحت فایل‌ها</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## ۲. استخراج و اجرا

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

**تمام بسته** را در پوشه‌ای خالی، مثلاً پوشهٔ `ku` در پوشهٔ کاربری خود، استخراج کنید. همهٔ فایل‌ها را کنار هم نگه دارید و فقط فایل اجرایی را جابه‌جا نکنید. در همان پوشه یک ترمینال باز کنید.

macOS / Linux:

```sh
./ku --version
```

Windows PowerShell:

```powershell
.\ku.exe --version
```

باید `ku 0.0.22` نمایش داده شود. اکنون می‌توانید فایل‌های `.ku` را اجرا و بررسی کنید؛ این کارها به نصب Rust نیاز ندارند.

<details>
<summary>اختیاری: اجرای ku از هر پوشه</summary>

اگر بسته را در `~/ku` استخراج کرده‌اید، این خط را به فایل راه‌اندازی پوستهٔ خود، مانند `~/.zshrc` یا `~/.bashrc`، اضافه کنید:

```sh
export PATH="$HOME/ku:$PATH"
```

در Windows، تنظیمات متغیرهای محیطی حساب کاربری را باز کنید و مسیر کامل پوشهٔ استخراج‌شده، مثلاً `%USERPROFILE%\ku`، را به متغیر کاربری `Path` اضافه کنید. ورودی‌های موجود را نگه دارید.

ترمینال تازه‌ای باز کنید و `ku --version` را اجرا کنید.

</details>

## ۳. نصب افزونهٔ VS Code

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

اگر Ku در `PATH` نیست، مقدار `ku.executablePath` را روی مسیر کامل `ku` یا در Windows روی `ku.exe` تنظیم کنید.

<details>
<summary>کامپایل برنامه‌های Ku خودتان</summary>

`ku run` و `ku check` به Rust نیاز ندارند. `ku build --backend runner` به پیونددهندهٔ سیستم و هویت دقیق کامپایلر Rust ثبت‌شده در SDK نصب‌شده نیاز دارد؛ بسته‌های v0.0.22 از **Rust 1.99.1** استفاده می‌کنند. `ku build --backend c` به کامپایلر C و پیونددهندهٔ پلتفرم مقصد نیاز دارد. برنامه‌های بومی پایگاه داده به کتابخانه‌های سازگار کلاینت نیز نیاز دارند که همراه بسته نیستند.

</details>

<details>
<summary>حذف نصب</summary>

ابتدا فایل‌های منبع و تنظیماتی را که خودتان ساخته‌اید نگه دارید، سپس پوشهٔ استخراج‌شده، ورودی اضافه‌شده به `PATH` و افزونهٔ VS Code را حذف کنید.

</details>

[گام بعد: اجرای اولین برنامه](/fa/docs/getting-started/)
