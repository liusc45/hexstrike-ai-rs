<p align="center">
  <img src="assets/hexstrike-logo.png" alt="Cangrejo con parche, el icono de este fork en Rust" width="220">
</p>

# hexstrike-ai-rs

Fork en Rust de [0x4m4/hexstrike-ai](https://github.com/0x4m4/hexstrike-ai). El servidor HTTP (`hexstrike_server.py`, Flask) está reescrito en Rust con axum. El cliente MCP sigue siendo el de Python y habla con este servidor por HTTP.

Lo hice porque probé el servidor original y se colgaba. El proceso dejaba de responder y no había forma útil de recuperarlo, así que reescribí el servidor. El contrato JSON que ya usa `hexstrike_mcp.py` se mantiene. La licencia sigue siendo MIT, la misma que upstream.

## Qué hace

`hexstrike serve` escucha en `127.0.0.1:8888` y expone las mismas rutas de herramientas. De 90 rutas de herramientas, 75 se ejecutan. Las otras 15, y las familias que en Python corrían dentro del proceso (`/api/visual`, `/api/intelligence`, `/api/bugbounty`, `/api/ai`, `/api/vuln-intel`), responden 501. `/api/python/*` responde 403. `/api/command` responde 403 salvo que arranques con `--allow-shell`.

El binario no trae nmap, nuclei ni el resto. Esas herramientas tienen que estar en el `PATH`.

El detalle de lo que coincide con Python y lo que no está en [MIGRATION.md](MIGRATION.md).

## Correrlo

Hace falta Rust estable (edition 2024, rustc 1.85 o más nuevo).

```bash
git clone https://github.com/liusc45/hexstrike-ai-rs
cd hexstrike-ai-rs
cargo build --release
./target/release/hexstrike serve
```

Si el puerto 8888 ya lo usa otra cosa:

```bash
./target/release/hexstrike serve --port 8899
```

Comprueba que responde:

```bash
curl -s http://127.0.0.1:8888/health
```

El cliente MCP no cambia. Solo apunta al servidor:

```bash
python hexstrike_mcp.py --server http://127.0.0.1:8888
```

Con Docker, el contenedor escucha en todas las interfaces y el mapeo lo dejas en loopback:

```bash
docker build -t hexstrike-ai-rs .
docker run --rm -p 127.0.0.1:8888:8888 hexstrike-ai-rs
```

`install.sh`, los paquetes y la imagen de ghcr.io salen al publicar un tag `vX.Y.Z`. Todavía no hay release. Cómo se corta uno está en [docs/PACKAGING.md](docs/PACKAGING.md).

## Flags

| Flag | Efecto |
|---|---|
| `--host` | Dirección de escucha. Por defecto `127.0.0.1`. También vale `localhost` o `::1`. |
| `--port` | Puerto. Por defecto `8888`. |
| `--allow-shell` | Activa `POST /api/command`. Sin esto responde 403. |

`HEXSTRIKE_HOST` y `HEXSTRIKE_PORT` hacen lo mismo. Un flag gana sobre la variable.

El proceso sale con código 0 al recibir SIGTERM o Ctrl-C.
