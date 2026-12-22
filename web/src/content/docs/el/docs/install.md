---
title: 'Εγκατάσταση και λήψη'
description: 'Εγκατάσταση και λήψη · Ku 0.0.22'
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

## 1. Λήψη του Ku

| Σύστημα | Λήψη                                                                                                  | JSON                                                                                      |
| ------- | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| macOS   | [ku-0.0.22-macos-arm64.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz)     | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-macos-arm64.tar.xz.manifest.json)   |
| Linux   | [ku-0.0.22-linux-x64-gnu.tar.xz](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-linux-x64-gnu.tar.xz.manifest.json) |
| Windows | [ku-0.0.22-windows-x64-msvc.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip) | [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-msvc.zip.manifest.json) |

<details>
<summary>Άλλες λήψεις και αθροίσματα ελέγχου</summary>

Windows x64 · GNU / MinGW-w64 · [ku-0.0.22-windows-x64-gnu.zip](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip) · [JSON](https://ku-lang.com/download/v0.0.22/ku-0.0.22-windows-x64-gnu.zip.manifest.json)

[SHA256SUMS](https://ku-lang.com/download/v0.0.22/SHA256SUMS) · [GitHub Releases](https://github.com/fengyanweb/ku/releases/tag/v0.0.22) · [kudl.baiduc.fun](https://kudl.baiduc.fun/)

- macOS · `shasum -a 256 <file>`
- Linux · `sha256sum <file>`
- Windows · `Get-FileHash -Algorithm SHA256 <file>`

</details>

## 2. Αποσυμπίεση και εκτέλεση

macOS ARM64 (Apple Silicon) · Linux x64 GNU · Windows x64 MSVC

macOS / Linux · `tar -xf <file>.tar.xz`

Αποσυμπιέστε **ολόκληρο το πακέτο** σε έναν κενό φάκελο, για παράδειγμα `ku` στον προσωπικό σας φάκελο. Κρατήστε όλα τα αρχεία μαζί· μη μετακινήσετε μόνο το εκτελέσιμο. Ανοίξτε ένα τερματικό σε αυτόν τον φάκελο.

macOS / Linux:

```sh
./ku --version
```

Windows PowerShell:

```powershell
.\ku.exe --version
```

Θα πρέπει να εμφανιστεί `ku 0.0.22`. Μπορείτε πλέον να εκτελείτε και να ελέγχετε αρχεία `.ku` χωρίς να εγκαταστήσετε Rust.

<details>
<summary>Προαιρετικά: χρήση του ku από οποιονδήποτε φάκελο</summary>

Αν αποσυμπιέσατε στο `~/ku`, προσθέστε αυτήν τη γραμμή στο αρχείο εκκίνησης του κελύφους σας, όπως `~/.zshrc` ή `~/.bashrc`:

```sh
export PATH="$HOME/ku:$PATH"
```

Στα Windows, ανοίξτε την επεξεργασία μεταβλητών περιβάλλοντος του λογαριασμού, επεξεργαστείτε το `Path` του χρήστη και προσθέστε την πλήρη διαδρομή του φακέλου, για παράδειγμα `%USERPROFILE%\ku`. Διατηρήστε τις υπάρχουσες καταχωρίσεις.

Ανοίξτε νέο τερματικό και εκτελέστε `ku --version`.

</details>

## 3. Εγκατάσταση της επέκτασης VS Code

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=ku-lang.ku-language) · [ku-language-0.0.22.vsix](https://github.com/fengyanweb/ku/releases/download/v0.0.22/ku-language-0.0.22.vsix)

Αν το Ku δεν είναι στο `PATH`, ορίστε το `ku.executablePath` στην πλήρη διαδρομή του `ku` (`ku.exe` στα Windows).

<details>
<summary>Μεταγλώττιση δικών σας προγραμμάτων Ku</summary>

Τα `ku run` και `ku check` δεν χρειάζονται Rust. Το `ku build --backend runner` χρειάζεται linker συστήματος και την ακριβή ταυτότητα του μεταγλωττιστή Rust που καταγράφει το εγκατεστημένο SDK· τα πακέτα v0.0.22 χρησιμοποιούν **Rust 1.99.1**. Το `ku build --backend c` χρειάζεται μεταγλωττιστή C και linker για την πλατφόρμα προορισμού. Τα εγγενή προγράμματα βάσεων δεδομένων χρειάζονται επίσης συμβατές βιβλιοθήκες πελάτη, που δεν περιλαμβάνονται.

</details>

<details>
<summary>Απεγκατάσταση</summary>

Κρατήστε τα δικά σας αρχεία πηγαίου κώδικα και ρυθμίσεων και μετά αφαιρέστε τον αποσυμπιεσμένο φάκελο, την καταχώριση που προσθέσατε στο `PATH` και την επέκταση του VS Code.

</details>

[Στη συνέχεια: εκτελέστε το πρώτο σας πρόγραμμα](/el/docs/getting-started/)
