# AetherPanel

AetherPanel is a native desktop panel for Minecraft servers, written in pure Rust with `eframe` / `egui`.
It has no browser, no Electron, no Docker and no database. It manages Java server processes directly with `tokio::process`, stores each server's settings in a local `server.toml`, and reads the live CPU/RAM of every Java process with `sysinfo`.

Low resource target: one small standalone executable, dark UI, minimal RAM.

## Download

Prebuilt binaries are published in [Releases](https://github.com/ExMarius/AetherPanel/releases/latest). Every push to `main` builds both platforms and publishes the release `v<version>` from `Cargo.toml`; pushing a tag `v*` also publishes a release with that tag.

- `aetherpanel-windows-x86_64.exe` — Windows 64-bit. Double-click to run.
- `aetherpanel-linux-x86_64` — Linux 64-bit. Run `chmod +x aetherpanel-linux-x86_64` and start it. Needs an X11 or Wayland desktop with OpenGL.

You do not need to install Java: when no Java 25 is found, the app offers a one-click portable JRE 25 download (Adoptium) inside `<data dir>/runtimes/java-25`. The app also checks GitHub Releases at startup and shows an update button in the sidebar when a newer version exists.

## Features (MVP, current step)

- Dashboard sidebar with all servers: Online / Starting / Offline / Stopping status, live RAM and CPU per server.
- No console window on Windows release builds (`windows_subsystem = "windows"`); Java child processes are started with `CREATE_NO_WINDOW`.
- Auto Java 25 Manager: uses a custom path, then `runtimes/java-25` from the app data folder, then `java` from PATH. If none is found, a popup offers "Instalează Java 25 & Pornește Serverul": the official Adoptium JRE 25 (x64) is downloaded with a progress bar, unpacked asynchronously (`.zip` on Windows, `.tar.gz` on Linux), saved to `server.toml` and the server starts right away. If the console reports `requires running the server with Java 25 or above` (for example a server saved with `java-21` or `java`), the same popup appears automatically and the new path is saved in `server.toml`.
- Default JVM flags for Java 25: `-XX:+UseZGC -XX:+AlwaysPreTouch -XX:+DisableExplicitGC` with `-Xms`/`-Xmx`. Generational ZGC is the default (and only) ZGC mode on Java 24+, so `-XX:+ZGenerational` is no longer passed (Java 25 warns about it and Java 26+ refuses to start with it). Aikar's G1GC flags stay available as an option per server.
- Console and Files tabs per server. Files tab lists folders and files with size and delete (with confirmation), ".. Back" navigation and a built-in text editor (Save / Close) for `server.properties`, `bukkit.yml`, `spigot.yml`, `paper-global.yml`, `.json`, `.toml`, `.txt`, `.log`, `.yml` files.
- Auto-updater: checks `releases/latest` on GitHub at startup; when the tag is a newer version than the app, the sidebar shows "Update disponibil (vX.Y.Z)". One click stops running servers, downloads the right executable, replaces the binary with `self-replace` and restarts the app.
- New Server ("egg"-style): name, RAM, port, folder, Aikar's flags, Java path. Type **Paper (latest)** downloads the latest PaperMC build (Fill v3 API) as `server.jar` and accepts `eula.txt`; type **Basic** creates only the base files.
- Start / Restart / Stop / Kill buttons. Stop writes the `stop` command into the Java process stdin for a safe save-and-exit. Restart stops and starts again automatically.
- Live console: stdout and stderr, ANSI colors removed, INFO/WARN/ERROR colors, auto-scroll, circular buffer limited to 5000 lines, command input with history (Up / Down).
- Live RAM/CPU for the Java process of the selected server.
- Everything blocking (processes, logs, downloads, sysinfo) runs on a separate `tokio` runtime; the UI never blocks. UI and runtime talk through `tokio::sync::mpsc` (UI to runtime) and `crossbeam-channel` (runtime to UI).
- Community prototype: online servers are published automatically when they reach **Online**. The matching Fabric client in `client/` discovers them automatically on a trusted LAN, with an optional shared HTTP registry. For other networks, the panel provides a Tailcat invitation and the client provides a **Join with code** screen; this flow does not require a Tailscale account. See `docs/community-prototype.md` for security limits.

Planned next steps (architecture already supports them): server settings tab, file manager and editor, `.zip` backups, more eggs (Purpur, Vanilla, Fabric), plugin/version management.

## Project structure

```
Cargo.toml
src/
  main.rs              tokio runtime + eframe window startup
  models.rs            shared types: ServerConfig, ServerStatus, UiCommand, DaemonEvent, EventSink
  config.rs            paths, server.toml / config.toml load & save, slugs, base files, ZGC + Aikar flags
  paper.rs             PaperMC Fill v3 API: latest build lookup + streaming jar download
  java.rs              Java 25 discovery + Adoptium portable JRE download & extraction
  files.rs             safe server folder paths, list/read/write/delete
  update.rs            GitHub release check + self-replace update
  server_manager.rs    async actor: child processes, stdin, stdout/stderr, stop/kill/restart, sysinfo, server creation, Java install, file ops, update
  community.rs         Tailcat child process and output parser (prototype)
  discovery.rs         automatic LAN announcements for community servers
  registry.rs          optional HTTP client for the community server registry
  app.rs               AetherApp state, event handling, eframe::App implementation
  ui/
    mod.rs
    theme.rs           dark theme, colors, card frame
    sidebar.rs         server list, New Server button, update banner
    server_view.rs     header, Start/Restart/Stop/Kill, RAM/CPU cards, Console/Files/Community tabs
    community.rs       Community discovery and Tailcat invitation controls
    console.rs         circular log buffer, log colors, command input
    files.rs           Files tab, delete confirmation, text editor window
    dialogs.rs         Java 21 install popup, update confirmation and progress
    create_server.rs   New Server dialog + progress window
    folder_picker.rs   small in-app folder browser

client/                 Fabric 1.21.1 client prototype (Tailcat forward + join UI)
  src/main/java/        Multiplayer server list, registry client and Tailcat process management
  src/test/java/        Tailcat forward output parser tests
  README.md             client build, install, and test instructions
registry/               in-memory HTTP registry prototype and tests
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
aikar_flags = false
extra_args = []
server_type = "paper"
mc_version = "26.4.1"
paper_build = 91
```

## Run

Requirements: Rust stable. Java is optional: the app can download a portable Java 25 JRE on first start.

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
