# AetherPanel

AetherPanel is a native desktop panel for Minecraft servers, written in pure Rust with `eframe` / `egui`.
It has no browser, no Electron, no Docker and no database. It manages Java server processes directly with `tokio::process`, stores each server's settings in a local `server.toml`, and reads the live CPU/RAM of every Java process with `sysinfo`.

Low resource target: one small standalone executable, dark UI, minimal RAM.

## Download

Prebuilt binaries are published in [Releases](https://github.com/ExMarius/AetherPanel/releases) on every push to `main` (tag `latest`) and on version tags (`v*`):

- `aetherpanel-windows-x86_64.exe` — Windows 64-bit. Double-click to run.
- `aetherpanel-linux-x86_64` — Linux 64-bit. Run `chmod +x aetherpanel-linux-x86_64` and start it. Needs an X11 or Wayland desktop with OpenGL.

You still need Java 21+ installed and available as `java` (or set the Java path in the New Server dialog).

## Features (MVP, current step)

- Dashboard sidebar with all servers: Online / Starting / Offline / Stopping status, live RAM and CPU per server.
- New Server ("egg"-style): name, RAM, port, folder, Aikar's flags, Java path. Type **Paper (latest)** downloads the latest PaperMC build (Fill v3 API) as `server.jar` and accepts `eula.txt`; type **Basic** creates only the base files.
- Start / Restart / Stop / Kill buttons. Stop writes the `stop` command into the Java process stdin for a safe save-and-exit. Restart stops and starts again automatically.
- Live console: stdout and stderr, ANSI colors removed, INFO/WARN/ERROR colors, auto-scroll, circular buffer limited to 5000 lines, command input with history (Up / Down).
- Live RAM/CPU for the Java process of the selected server.
- Everything blocking (processes, logs, downloads, sysinfo) runs on a separate `tokio` runtime; the UI never blocks. UI and runtime talk through `tokio::sync::mpsc` (UI to runtime) and `crossbeam-channel` (runtime to UI).

Planned next steps (architecture already supports them): server settings tab, file manager and editor, `.zip` backups, more eggs (Purpur, Vanilla, Fabric), plugin/version management.

## Project structure

```
Cargo.toml
src/
  main.rs              tokio runtime + eframe window startup
  models.rs            shared types: ServerConfig, ServerStatus, UiCommand, DaemonEvent, EventSink
  config.rs            paths, server.toml / config.toml load & save, slugs, base files, Aikar's flags
  paper.rs             PaperMC Fill v3 API: latest build lookup + streaming jar download
  server_manager.rs    async actor: child processes, stdin, stdout/stderr, stop/kill/restart, sysinfo, server creation
  app.rs               AetherApp state, event handling, eframe::App implementation
  ui/
    mod.rs
    theme.rs           dark theme, colors, card frame
    sidebar.rs         server list + New Server button
    server_view.rs     header, Start/Restart/Stop/Kill, RAM/CPU cards, console layout
    console.rs         circular log buffer, log colors, command input
    create_server.rs   New Server dialog + progress window
    folder_picker.rs   small in-app folder browser
```

## Files written on disk

- App data folder: `~/.local/share/AetherPanel` (Linux) or `%APPDATA%\AetherPanel` (Windows). Override with the `AETHER_DATA_DIR` environment variable.
- `config.toml` there holds the list of known server folders.
- Each server folder has `server.toml`, `eula.txt`, `server.properties`, and `server.jar`.

Example `server.toml`:

```toml
name = "Survival SMP"
ram_mb = 2048
java_path = "java"
jar_file = "server.jar"
port = 25565
aikar_flags = true
extra_args = []
server_type = "paper"
mc_version = "26.4.1"
paper_build = 91
```

## Run

Requirements: Rust stable, a Java 21+ (or newer for new Minecraft versions) executable available as `java` or set in the dialog.

```bash
cargo run --release
```

Release profile is tuned for size and speed: `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`.

On Linux the window uses OpenGL (`glow`) through X11 or Wayland. TLS for PaperMC downloads uses pure Rust `rustls` + `ring`, so OpenSSL is not needed.

## Tests

```bash
cargo test
```

Unit tests cover config/creation validation, slug generation, ANSI line cleaning, the circular console buffer and log level classification.
