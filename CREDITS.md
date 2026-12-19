# Credits and legal notices / Créditos y avisos legales

[English](#english) | [Español](#español)

## English

### Project and author

- **Project:** ivms-rs — <https://github.com/teksuox/ivms-rs>
- **Author and maintainer:** Teksuox ([@teksuox](https://github.com/teksuox))
- **Made with AI:** the code and documentation were created with AI
  assistance (OpenCode coding agent, DeepSeek V4.1 Flash model), directed and
  reviewed by the author. AI-generated output can contain errors; review it
  before relying on it.

### Third-party acknowledgements

- **go2rtc** by AlexxIT (Alexey Khit) and contributors —
  <https://github.com/AlexxIT/go2rtc> — MIT License, Copyright (c) 2022 Alexey
  Khit. Optional external live-video sidecar. It is not committed to the
  source repository; release packages include the binary together with its
  license text (`LICENSE-go2rtc.txt`).
- **YOLOX** by Megvii (Megvii-BaseDetection) and contributors —
  <https://github.com/Megvii-BaseDetection/YOLOX> — Apache License 2.0. The
  optional person detector runs the official `yolox_nano.onnx` model (release
  `0.1.1rc0`). The model is not committed to the source repository; release
  packages include it with `LICENSE-YOLOX.txt`.
- **ONNX Runtime** by Microsoft and contributors —
  <https://github.com/microsoft/onnxruntime> — MIT License. Dynamically loaded
  at runtime (`onnxruntime.dll` on Windows, `libonnxruntime.so` on Linux) to
  execute the YOLOX-Nano model. Release packages include version 1.31.1 and
  its license (`LICENSE-onnxruntime.txt`).
- **Telegram Bot API** — optional alerts send camera screenshots to
  <https://api.telegram.org> (or a Bot API base you configure). This project
  is independent and not affiliated with or endorsed by Telegram; use of
  Telegram is governed by its own terms and privacy policy.
- **Rust dependencies** pinned in [`ivms-rs/Cargo.lock`](ivms-rs/Cargo.lock)
  remain under their respective licenses (for example `reqwest`,
  `tiny_http`, `clap`, `serde_json`, `argon2`, `hmac`, `sha2`, `md-5`,
  `thiserror`, `anyhow`, `rand_core`, `windows-sys`, `libc`, `ksni`, `ort`,
  `image`, and `chrono`).
- **Inno Setup** — used only to build the optional Windows installer; it is
  not distributed in this repository.

### Trademarks and independence

Hikvision, iVMS-4200, and other product names are trademarks or registered
trademarks of their respective owners. This project is independent and is not
affiliated with, endorsed by, or sponsored by Hikvision. It contains no
Hikvision binaries, SDKs, or proprietary source code. ISAPI endpoint names
and protocol details are used solely for interoperability with equipment you
own or are authorized to access.

### License and permitted use

The project is released under the **MIT License** (see [LICENSE](LICENSE)).
You may use, copy, modify, and distribute it, including for commercial
purposes, provided you retain the copyright and permission notice. The
software is provided "as is", without warranty, and the licensor is not liable
for damages, to the extent permitted by law. Bundled third-party components
(go2rtc, YOLOX model, ONNX Runtime, and Rust crates) remain under their own
licenses as described above; the project's MIT license does not replace them.

### Legal and compliance disclaimer

You are solely responsible for how you use this software. You must comply
with applicable laws and regulations (including privacy, surveillance, data
protection, computer-misuse, and export laws), contractual obligations, and
device terms. Do not use it on equipment or networks you do not own or have
permission to access. Person detection runs locally, but if you enable
Telegram alerts, camera screenshots may be uploaded to Telegram or to another
Bot API server you configure; only enable alerts where you have a lawful basis
and have informed affected people as required. This document is not legal
advice; consult a qualified lawyer for your jurisdiction.

## Español

### Proyecto y autor

- **Proyecto:** ivms-rs — <https://github.com/teksuox/ivms-rs>
- **Autor y responsable:** Teksuox ([@teksuox](https://github.com/teksuox))
- **Hecho con IA:** el código y la documentación se crearon con asistencia de
  IA (agente de programación OpenCode, modelo DeepSeek V4.1 Flash), bajo la
  dirección y revisión del autor. El contenido generado por IA puede contener
  errores; revísalo antes de confiar en él.

### Reconocimiento a terceros

- **go2rtc** de AlexxIT (Alexey Khit) y colaboradores —
  <https://github.com/AlexxIT/go2rtc> — licencia MIT, Copyright (c) 2022 Alexey
  Khit. Sidecar externo opcional para vídeo en vivo; no se incluye en el
  repositorio fuente, pero los paquetes de release incluyen el binario junto
  con su texto de licencia (`LICENSE-go2rtc.txt`).
- **YOLOX** de Megvii (Megvii-BaseDetection) y colaboradores —
  <https://github.com/Megvii-BaseDetection/YOLOX> — licencia Apache 2.0. El
  detector opcional de personas usa el modelo oficial `yolox_nano.onnx`
  (release `0.1.1rc0`). El modelo no se incluye en el repositorio fuente; los
  paquetes de release lo incluyen con `LICENSE-YOLOX.txt`.
- **ONNX Runtime** de Microsoft y colaboradores —
  <https://github.com/microsoft/onnxruntime> — licencia MIT. Se carga
  dinámicamente en tiempo de ejecución (`onnxruntime.dll` en Windows,
  `libonnxruntime.so` en Linux) para ejecutar el modelo YOLOX-Nano. Los
  paquetes de release incluyen la versión 1.31.1 y su licencia
  (`LICENSE-onnxruntime.txt`).
- **Telegram Bot API** — los avisos opcionales envían capturas de cámaras a
  <https://api.telegram.org> (o a la base de Bot API que configures). Este
  proyecto es independiente y no está afiliado ni respaldado por Telegram; el
  uso de Telegram se rige por sus propios términos y política de privacidad.
- **Dependencias de Rust** fijadas en [`ivms-rs/Cargo.lock`](ivms-rs/Cargo.lock):
  cada crate conserva su propia licencia (por ejemplo `reqwest`, `tiny_http`,
  `clap`, `serde_json`, `argon2`, `hmac`, `sha2`, `md-5`, `thiserror`,
  `anyhow`, `rand_core`, `windows-sys`, `libc`, `ksni`, `ort`, `image` y
  `chrono`).
- **Inno Setup** — se usa solo para generar el instalador opcional de Windows;
  no se distribuye en este repositorio.

### Marcas y independencia

Hikvision, iVMS-4200 y otros nombres de productos son marcas comerciales o
marcas registradas de sus respectivos propietarios. Este proyecto es
independiente y no está afiliado, respaldado ni patrocinado por Hikvision.
No contiene binarios, SDK ni código fuente propietario de Hikvision. Los
nombres de endpoints ISAPI y los detalles de protocolo se usan únicamente
para la interoperabilidad con equipos propios o para los que se tenga
autorización de acceso.

### Licencia y uso permitido

El proyecto se publica bajo la **licencia MIT** (consulta [LICENSE](LICENSE)).
Puedes usar, copiar, modificar y distribuir el software, incluso con fines
comerciales, siempre que conserves el aviso de copyright y permiso. El software
se ofrece "tal cual", sin garantías, y el licenciante no responde de daños en
la medida permitida por la ley. Los componentes de terceros incluidos (go2rtc,
modelo YOLOX, ONNX Runtime y crates de Rust) conservan sus propias licencias
según lo descrito arriba; la licencia MIT del proyecto no las sustituye.

### Aviso legal y de cumplimiento

Eres el único responsable del uso que hagas del software. Debes cumplir las
leyes y normativas aplicables (incluidas las de privacidad, videovigilancia,
protección de datos, uso indebido de sistemas informáticos y exportación),
los compromisos contractuales y las condiciones de los equipos. No lo uses
en equipos o redes que no sean tuyos ni para los que no tengas permiso de
acceso. La detección de personas se ejecuta en local, pero si activas los
avisos por Telegram se pueden subir capturas de las cámaras a Telegram o a otro
servidor de Bot API que configures; actívalos solo si tienes base legal y has
informado a las personas afectadas según corresponda. Este documento no
constituye asesoramiento jurídico; consulta a un abogado cualificado en tu
jurisdicción.
