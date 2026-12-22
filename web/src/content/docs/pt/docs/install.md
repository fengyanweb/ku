---
title: 'Instalação e downloads'
description: 'Instalação e downloads · Ku 0.0.22'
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

## 1. Baixar o Ku

| Sistema | Baixar                                                                                                | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>Outros downloads e somas de verificação</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. Extrair e executar

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

Extraia o **pacote completo** para uma pasta vazia, como `ku` na sua pasta de usuário. Mantenha todos os arquivos juntos; não mova apenas o executável. Abra um terminal nessa pasta.

macOS / Linux:

```sh
./ku --version
```

Windows PowerShell:

```powershell
.\ku.exe --version
```

A saída deve ser `ku 0.0.22`. Você já pode executar e verificar arquivos `.ku`; essas operações não exigem a instalação do Rust.

<details>
<summary>Opcional: usar ku em qualquer pasta</summary>

Se você extraiu para `~/ku`, adicione esta linha ao arquivo de inicialização do seu shell, como `~/.zshrc` ou `~/.bashrc`:

```sh
export PATH="$HOME/ku:$PATH"
```

No Windows, abra «Editar as variáveis de ambiente da sua conta», edite o `Path` do usuário e adicione o caminho completo da pasta extraída, por exemplo `%USERPROFILE%\ku`. Mantenha as entradas existentes.

Abra um novo terminal e execute `ku --version`.

</details>

## 3. Instalar a extensão do VS Code

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

Se o Ku não estiver no `PATH`, defina `ku.executablePath` como o caminho completo de `ku` (`ku.exe` no Windows).

<details>
<summary>Compilar seus próprios programas Ku</summary>

`ku run` e `ku check` não exigem Rust. `ku build --backend runner` exige um vinculador do sistema e a identidade exata do compilador Rust registrada no SDK instalado; os pacotes v0.0.22 usam **Rust 1.99.1**. `ku build --backend c` exige um compilador C e um vinculador para o destino. Programas nativos de banco de dados também precisam das bibliotecas cliente correspondentes, não incluídas no pacote.

</details>

<details>
<summary>Desinstalar</summary>

Preserve os arquivos-fonte e as configurações que criou. Depois remova a pasta extraída, a entrada adicionada ao `PATH` e a extensão do VS Code.

</details>

[Próximo passo: executar seu primeiro programa](/pt/docs/getting-started/)
