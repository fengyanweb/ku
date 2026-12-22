---
title: '설치 및 다운로드'
description: '설치 및 다운로드 · Ku 0.0.22'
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

## 1. Ku 다운로드

| 시스템  | 다운로드                                                                                              | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>기타 다운로드 및 체크섬</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. 압축 해제 후 실행

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

**전체 패키지**를 사용자 폴더의 `ku` 같은 빈 폴더에 압축 해제하세요. 모든 파일을 함께 보관하고 실행 파일만 옮기지 마세요. 해당 폴더에서 터미널을 엽니다.

macOS / Linux:

```sh
./ku --version
```

Windows PowerShell:

```powershell
.\ku.exe --version
```

`ku 0.0.22`가 표시되면 준비가 끝납니다. `.ku` 파일 실행과 검사에는 Rust를 설치할 필요가 없습니다.

<details>
<summary>선택 사항: 모든 폴더에서 ku 사용</summary>

`~/ku`에 압축을 풀었다면 셸 시작 파일(예: `~/.zshrc` 또는 `~/.bashrc`)에 다음 줄을 추가하세요:

```sh
export PATH="$HOME/ku:$PATH"
```

Windows에서 «계정의 환경 변수 편집»을 열고 사용자 `Path`에 압축 해제한 폴더의 전체 경로(예: `%USERPROFILE%\ku`)를 추가하세요. 기존 항목은 유지하세요.

새 터미널을 열고 `ku --version`을 실행하세요.

</details>

## 3. VS Code 확장 설치

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

Ku를 `PATH`에 추가하지 않았다면 `ku.executablePath`를 `ku`(Windows에서는 `ku.exe`)의 전체 경로로 설정하세요.

<details>
<summary>자신의 Ku 프로그램 컴파일</summary>

`ku run`과 `ku check`에는 Rust가 필요하지 않습니다. `ku build --backend runner`에는 시스템 링커와 설치된 SDK에 기록된 식별 정보가 정확히 일치하는 Rust 컴파일러가 필요합니다. v0.0.22 패키지는 **Rust 1.99.1**을 사용합니다. `ku build --backend c`에는 대상 플랫폼의 C 컴파일러와 링커가 필요합니다. 네이티브 데이터베이스 프로그램에는 패키지에 포함되지 않은 해당 클라이언트 라이브러리도 필요합니다.

</details>

<details>
<summary>제거</summary>

직접 만든 소스와 설정을 보관한 다음 압축 해제한 폴더, 추가한 `PATH` 항목, VS Code 확장을 삭제하세요.

</details>

[다음 단계: 첫 프로그램 실행](/ko/docs/getting-started/)
