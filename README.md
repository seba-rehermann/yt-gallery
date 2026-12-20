# YT Gallery

Una portada de escritorio para tus canales de YouTube: ves los últimos videos de cada canal, ordenados por canal, con tus favoritos primero. Un clic en un video lo reproduce **sin descargarlo**, con `mpv` + `yt-dlp`.

- Sin cuenta de Google ni inicio de sesión.
- Sin Shorts.
- Tus canales y favoritos quedan solo en tu computadora.

## Instalar

Hace falta Linux de 64 bits basado en **Debian o Ubuntu** (Ubuntu 22.04+, Debian 12+, Linux Mint 21+).

### Opción 1: paquete .deb (la más rápida)

Descargá `yt-gallery_amd64.deb` desde la [página de releases](https://github.com/seba-rehermann/yt-gallery/releases/latest) y después:

```bash
sudo apt install ./yt-gallery_amd64.deb
```

Se instala en segundos, junto con `mpv` y lo que haga falta. No compila nada.

### Windows 10 / 11

Descargá el instalador `YT Gallery_..._x64-setup.exe` desde la [página de releases](https://github.com/seba-rehermann/yt-gallery/releases/latest) y ejecutalo. No pide permisos de administrador, y trae `mpv` adentro. La primera vez que abrís la app descarga sola `yt-dlp`. Todavía no hay notificaciones de escritorio en Windows.

El `.exe` y el `.deb` los compila GitHub Actions a partir de este código: ver "Para desarrolladores".

### Opción 2: instalador que compila la app

Si no tenés el `.deb`, el instalador lo compila en tu PC:

```bash
chmod +x yt-gallery-instalador.sh
./yt-gallery-instalador.sh
```

El instalador te pide confirmación y se ocupa de todo: dependencias del sistema (pide tu contraseña de `sudo`), Rust, `mpv`, `yt-dlp`, compilar la app y crear el ícono en el escritorio. **La primera vez tarda entre 10 y 20 minutos**, sobre todo compilando. Necesita internet.

Opciones útiles:

| Opción | Qué hace |
|---|---|
| `-y` | No pregunta nada, acepta todo |
| `--simular` | Muestra qué haría sin cambiar nada |
| `--sin-deps` | Salta la instalación de paquetes del sistema |
| `--sin-compilar` | Solo instala los archivos, no compila |
| `--dir CARPETA` | Instala en otra carpeta (por defecto `~/yt-gallery`) |

## Usar

1. Abrí **YT Gallery** desde el ícono del escritorio o el menú de aplicaciones.
2. Tocá ⚙ y agregá canales:
   - **Agregar canal:** pegá `@NombreDelCanal`, la URL del canal o su ID (`UC...`).
     Tip: en YouTube, **Más → Compartir canal** te da la URL lista.
   - **Importar handles:** un archivo con la cabecera `handle,nombre,favorito` y una línea por canal. Ejemplo: `ejemplocanal,Canal de ejemplo,1`
   - **Importar CSV de Google Takeout** (`subscriptions.csv`): suma los canales que no tengas y pide confirmación antes.
3. Tocá la ☆ junto al nombre de un canal para marcarlo como favorito. Los favoritos aparecen primero al actualizar.
4. **↻ Actualizar** trae los videos nuevos. Un clic en una miniatura abre el video en `mpv`, en una ventana (no en pantalla completa) con su barra de tiempo. Para pantalla completa: tecla `f` o doble clic.

### Otras funciones

- **🔍 Buscar canales:** escribí un nombre o un tema y agregá canales desde los resultados, sin cuenta de Google. El botón **YOUTUBE** abre youtube.com en tu navegador.
- **Abre al instante:** muestra lo último que bajó mientras actualiza en segundo plano. Si un canal falla, conserva su copia anterior.
- **Nuevos:** los videos publicados desde la última vez que abriste la app llevan la etiqueta NUEVO, y cada canal muestra cuántos tiene.
- **Pestaña ★ Favoritos:** pegá la URL de un video suelto o de una lista de reproducción (`…?list=…`) y se guarda ahí. Las listas muestran sus primeros videos, en el orden de la lista (como mucho 15), y se actualizan con **↻ Actualizar**. También podés guardar cualquier video con la ☆ de su tarjeta; tocando ★ se quita.
- **Temas:** en ⚙, escribí un tema al lado de cada canal; arriba de Videos y Shorts aparecen botones para filtrar.
- **Pestaña Shorts:** los shorts de todos tus canales en una sola lista, los más nuevos primero (hasta 5 por canal). La pestaña muestra cuántos son nuevos, y los favoritos también avisan por notificación. Se abren en una ventana vertical. Salen del mismo RSS que los videos, que trae los últimos 15 de cada canal entre ambos.
- **Buscador** (`Ctrl+F`): filtra por canal o por título, sin importar tildes. `Esc` lo limpia.
- **Duración y EN VIVO:** se ven sobre la miniatura. Se leen de YouTube en segundo plano y se guardan para no repetirlas.
- **🔴 Directos:** al tocar el botón, la app pregunta a cada canal si está transmitiendo ahora o tiene un estreno programado (el RSS de YouTube suele no mostrar los directos). Tarda un rato con muchos canales y no repite la búsqueda por 5 minutos; **Actualizar** dentro de Directos la fuerza.
- **Calidad máxima y subtítulos:** en ⚙. Cada video recuerda dónde lo dejaste y retoma ahí.
- **Actualizar solo cada…:** cada 15 minutos, 30, 1 hora o 3 horas, sin interrumpir lo que estés mirando.
- **Notificaciones:** aviso de escritorio cuando un canal favorito sube un video (usa `notify-send`, paquete `libnotify-bin`; el `.deb` lo recomienda).

## Mantenimiento

La app descarga sola su propio `yt-dlp` la primera vez que la abrís (queda en `~/.local/bin`).

Si un video deja de reproducir, casi siempre es que YouTube cambió algo y `yt-dlp` quedó viejo: abrí ⚙ y tocá **Actualizar yt-dlp**.

Tus canales se guardan en `~/.local/share/dev.local.yt-gallery/config.json`.

## Desinstalar

Si la instalaste con el `.deb`:

```bash
sudo apt remove yt-gallery
```

Si la instalaste con el instalador:

```bash
rm -rf ~/yt-gallery ~/.local/share/dev.local.yt-gallery
rm -f ~/.local/share/applications/yt-gallery.desktop ~/Desktop/yt-gallery.desktop
```

## Para desarrolladores

**Compilar en GitHub (Windows y Linux).** El archivo `.github/workflows/compilar.yml` le dice a GitHub cómo compilar. Al subir cambios a `main` (o con **Actions → Compilar YT Gallery → Run workflow**) genera, en unos 15 minutos, el instalador de Windows y el `.deb`. Se descargan al final de la página de esa ejecución, en **Artifacts**.

Para generar el `.deb` (usa Docker con Ubuntu 22.04, así sirve en distribuciones más viejas):

```bash
./construir-deb.sh      # deja yt-gallery_amd64.deb en la carpeta actual
```

Tauri 2 + Rust; el frontend es HTML/CSS/JS sin framework ni Node.

```bash
cargo install tauri-cli --version "^2" --locked
cargo tauri dev            # desarrollo (sirve src/ con dev-server.py)
cargo tauri build --no-bundle   # ejecutable en src-tauri/target/release/yt-gallery
```

## Notas

- El feed RSS de YouTube trae como mucho los últimos ~15 videos por canal; la app muestra 5 por defecto.
- Los Shorts se filtran por la URL `/shorts/` o `#shorts` en el título.
- La app usa solo los feeds públicos de YouTube; no se conecta a ningún servidor propio.

## Licencia

El código de YT Gallery se distribuye bajo la [licencia MIT](LICENSE): podés usarlo, copiarlo, modificarlo y redistribuirlo, siempre que conserves el aviso de copyright. Va sin garantía.

El instalador de Windows incluye [mpv](https://mpv.io/), que se distribuye bajo la licencia GPL. Su código fuente y su licencia están en la página de [mpv](https://github.com/mpv-player/mpv).
