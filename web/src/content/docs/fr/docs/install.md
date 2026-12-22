---
title: 'Installation et téléchargements'
description: 'Installation et téléchargements · Ku 0.0.22'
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

## 1. Télécharger Ku

| Système | Télécharger                                                                                           | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>Autres téléchargements et sommes de contrôle</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. Extraire et lancer

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

Extrayez le **paquet complet** dans un dossier vide, par exemple `ku` dans votre dossier utilisateur. Conservez tous les fichiers ensemble ; ne déplacez pas uniquement l’exécutable. Ouvrez un terminal dans ce dossier.

macOS / Linux :

```sh
./ku --version
```

Windows PowerShell :

```powershell
.\ku.exe --version
```

La commande doit afficher `ku 0.0.22`. Vous pouvez maintenant exécuter et vérifier les fichiers `.ku` ; ces opérations ne nécessitent pas Rust.

<details>
<summary>Facultatif : utiliser ku depuis n’importe quel dossier</summary>

Si vous avez extrait le paquet dans `~/ku`, ajoutez cette ligne au fichier de démarrage de votre shell, par exemple `~/.zshrc` ou `~/.bashrc` :

```sh
export PATH="$HOME/ku:$PATH"
```

Sous Windows, ouvrez « Modifier les variables d’environnement de votre compte », modifiez le `Path` utilisateur et ajoutez le chemin complet du dossier extrait, par exemple `%USERPROFILE%\ku`. Conservez les entrées existantes.

Ouvrez un nouveau terminal et exécutez `ku --version`.

</details>

## 3. Installer l’extension VS Code

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

Si Ku n’est pas dans le `PATH`, définissez `ku.executablePath` sur le chemin complet de `ku` (`ku.exe` sous Windows).

<details>
<summary>Compiler vos propres programmes Ku</summary>

`ku run` et `ku check` ne nécessitent pas Rust. `ku build --backend runner` exige un éditeur de liens système et l’identité exacte du compilateur Rust enregistrée dans le SDK installé ; les paquets v0.0.22 utilisent **Rust 1.99.1**. `ku build --backend c` exige un compilateur C et un éditeur de liens pour la cible. Les programmes natifs de base de données nécessitent aussi les bibliothèques clientes correspondantes, non incluses.

</details>

<details>
<summary>Désinstaller</summary>

Conservez les sources et configurations que vous avez créées, puis supprimez le dossier extrait, l’entrée ajoutée au `PATH` et l’extension VS Code.

</details>

[Suite : exécuter votre premier programme](/fr/docs/getting-started/)
