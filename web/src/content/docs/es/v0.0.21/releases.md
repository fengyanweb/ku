---
title: 'Notas de versiones'
description: 'Versión · Ku'
kuVersion: '0.0.21'
verifiedAt: '2026-11-09'
sources:
  [
    'docs/v0.0.18.md',
    'docs/v0.0.18-worklog.md',
    'docs/history.md',
    'Cargo.toml',
    'docs/v0.0.18-r1.md',
  ]
slug: es/v0.0.21/releases
---

## 0.0.20

Ku 0.0.20 reúne correcciones del runtime y mejoras de CLI, SDK y herramientas de VS Code. Los paquetes nuevos usan Rust 1.99.1; la compilación predeterminada exige la identidad exacta del compilador registrada por el SDK instalado. Vuelve a compilar los programas nativos tras actualizar. La implementación JSON predeterminada no cambia.

[Release · SHA256SUMS](https://github.com/fengyanweb/ku/releases/tag/v0.0.20) · [Install](/es/v0.0.21/docs/install/) · [Release notes](https://github.com/fengyanweb/ku/blob/v0.0.20/docs/v0.0.20.en.md)

## 0.0.19

La documentación actual corresponde a Ku 0.0.19, una versión preliminar experimental con la misma versión de CLI y extensión de VS Code. La disponibilidad, los archivos y las sumas de comprobación dependen del GitHub Release real.

[Release · SHA256SUMS](https://github.com/fengyanweb/ku/releases/tag/v0.0.19) · [Installation](/es/v0.0.19/docs/install/) · [Release notes (English)](https://github.com/fengyanweb/ku/blob/v0.0.19/docs/v0.0.19.en.md) · [Known issues (English)](https://github.com/fengyanweb/ku/blob/v0.0.19/docs/v0.0.19-known-issues.en.md)

## v0.0.18

Corrige la evaluación repetida de receptores en cadenas de llamadas, las constantes float de C nativo y `time.date(Time): Date!`, y actualiza la extensión de VS Code.

- JSON: `encode`/`decode` comparten `stringify`/`parse`, incluida la corrección de ida y vuelta de `1e20`.

[Descargar Ku 0.0.18](https://github.com/fengyanweb/ku/releases/tag/v0.0.18-r1) · [Compatibilidad de plataformas y backends](/es/v0.0.18/docs/support/)

## v0.0.17 · Versión preliminar experimental

Cambios principales:

- Los parámetros prestados síncronos de solo lectura utilizan `&name: T`, con argumentos de llamada normales. Los parámetros normales con propiedad conservan la semántica de movimiento.
- El subconjunto del parser autohospedado añade `while` con llaves, con límites de anidación y número de instrucciones.
- Los archivos incluyen las dependencias Rust correspondientes para el ejecutor predeterminado y un paquete TLS del destino. Siguen siendo necesarias las cadenas de herramientas externas apropiadas.

Las descargas cubren Windows x64, Linux x64 y macOS arm64. Los siete recursos de la versión son tres archivos de plataforma, tres manifiestos y `SHA256SUMS`. Consulta la [instalación](https://github.com/fengyanweb/ku/releases/tag/v0.0.17) y las [notas completas de la versión](https://github.com/fengyanweb/ku/releases/tag/v0.0.17).

### Compatibilidad y límites

Ku sigue siendo experimental y no está listo para producción. La versión 0.0.x no promete compatibilidad de código fuente ni de la ABI C/FFI generada. Recompila los artefactos nativos correspondientes al actualizar. Los parámetros async prestados, el autohospedaje completo y async nativo completo quedan fuera de esta versión.

El ejecutor predeterminado solo incorpora el código fuente de entrada; los módulos importados siguen necesitando sus ubicaciones originales. Los clientes de bases de datos son solo nativos. Comprueba los límites de servidor real, TLS y estado de sesión de cada controlador. El código propio de Ku sigue sin tener una concesión de licencia de código abierto.
