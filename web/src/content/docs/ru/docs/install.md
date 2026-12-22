---
title: 'Установка и загрузка'
description: 'Установка и загрузка · Ku 0.0.22'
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

## 1. Скачать Ku

| Система | Скачать                                                                                               | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>Другие загрузки и контрольные суммы</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. Распаковать и запустить

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

Распакуйте **весь пакет** в пустую папку, например `ku` в домашнем каталоге. Храните все файлы вместе; не переносите отдельно исполняемый файл. Откройте терминал в этой папке.

macOS / Linux:

```sh
./ku --version
```

Windows PowerShell:

```powershell
.\ku.exe --version
```

Должно появиться `ku 0.0.22`. Теперь можно запускать и проверять файлы `.ku`; для этих операций устанавливать Rust не нужно.

<details>
<summary>Необязательно: запуск ku из любой папки</summary>

Если пакет распакован в `~/ku`, добавьте эту строку в файл запуска оболочки, например `~/.zshrc` или `~/.bashrc`:

```sh
export PATH="$HOME/ku:$PATH"
```

В Windows откройте «Изменение переменных среды для учетной записи», измените пользовательскую переменную `Path` и добавьте полный путь к распакованной папке, например `%USERPROFILE%\ku`. Сохраните существующие записи.

Откройте новый терминал и выполните `ku --version`.

</details>

## 3. Установить расширение VS Code

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

Если Ku отсутствует в `PATH`, укажите в `ku.executablePath` полный путь к `ku` (`ku.exe` в Windows).

<details>
<summary>Компиляция собственных программ Ku</summary>

`ku run` и `ku check` не требуют Rust. Команда `ku build --backend runner` требует системный компоновщик и точное соответствие компилятора Rust идентификатору в установленном SDK; пакеты v0.0.22 используют **Rust 1.99.1**. Для `ku build --backend c` нужны компилятор C и компоновщик целевой платформы. Нативным программам для баз данных также нужны соответствующие клиентские библиотеки, не входящие в пакет.

</details>

<details>
<summary>Удаление</summary>

Сохраните созданные вами исходные файлы и настройки, затем удалите распакованную папку, добавленную запись `PATH` и расширение VS Code.

</details>

[Далее: запуск первой программы](/ru/docs/getting-started/)
