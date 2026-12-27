package com.aetherpanel.community;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Owns one Tailcat CLI forward process and its loopback listener address. */
public final class TailcatProcess implements AutoCloseable {
    private static final Pattern FORWARDING = Pattern.compile("# forwarding (\\S+) ->");
    private static final String LINUX_RESOURCE = "/tailcat/tailcat-linux-x86_64";
    private static final String WINDOWS_RESOURCE = "/tailcat/tailcat-windows-x86_64.exe";

    private final Process process;
    private final CompletableFuture<String> ready = new CompletableFuture<>();
    private final AtomicBoolean closing = new AtomicBoolean();
    private volatile String recentOutput = "";

    private TailcatProcess(Process process) {
        this.process = process;
        Thread.ofVirtual().name("aether-tailcat-stderr").start(this::readStderr);
        Thread.ofVirtual().name("aether-tailcat-stdout").start(this::drainStdout);
        process.onExit().thenAccept(exited -> {
            if (!closing.get()) {
                ready.completeExceptionally(new IOException(
                        "Tailcat exited with status " + exited.exitValue() + formatOutput()));
            }
        });
    }

    public static TailcatProcess start(String invitation, int port) throws IOException {
        String value = invitation.trim();
        if (value.length() < 12 || !value.startsWith("tc")
                || value.chars().anyMatch(ch -> Character.isWhitespace(ch))) {
            throw new IOException("Invalid Tailcat invitation. Copy the complete tc... address from AetherPanel.");
        }
        if (port < 1 || port > 65535) {
            throw new IOException("Invalid Minecraft server port: " + port);
        }

        String executable = System.getenv("AETHER_TAILCAT");
        if (executable == null || executable.isBlank()) {
            try {
                executable = bundledExecutable();
            } catch (IOException e) {
                throw new IOException("Cannot prepare the bundled Tailcat runtime: " + e.getMessage(), e);
            }
        }
        if (executable == null || executable.isBlank()) {
            executable = isWindows() ? "tailcat.exe" : "tailcat";
        }
        List<String> command = new ArrayList<>(List.of(
                executable,
                "--key=new",
                "forward",
                "--bind=127.0.0.1",
                value,
                portMapping(port)));
        try {
            return new TailcatProcess(new ProcessBuilder(command).start());
        } catch (IOException e) {
            throw new IOException("Cannot start Tailcat '" + executable
                    + "'. Use the complete AetherPanel package or set AETHER_TAILCAT to a Tailcat executable.", e);
        }
    }

    private static boolean isWindows() {
        return osName().contains("windows");
    }

    private static boolean isLinux() {
        return osName().contains("linux");
    }

    private static String osName() {
        return System.getProperty("os.name", "").toLowerCase(Locale.ROOT);
    }

    /**
     * Extracts the platform-specific Tailcat binary bundled in this mod JAR.
     * The hash in the file name makes repeated extraction safe and avoids
     * reusing a file from a different Tailcat build.
     */
    private static synchronized String bundledExecutable() throws IOException {
        final String resource;
        if (isWindows()) {
            resource = WINDOWS_RESOURCE;
        } else if (isLinux()) {
            resource = LINUX_RESOURCE;
        } else {
            return null;
        }

        final byte[] data;
        try (InputStream input = TailcatProcess.class.getResourceAsStream(resource)) {
            if (input == null) {
                return null;
            }
            data = input.readAllBytes();
        }
        if (data.length == 0) {
            throw new IOException("The bundled Tailcat runtime is empty.");
        }

        final String hash;
        try {
            hash = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(data));
        } catch (NoSuchAlgorithmException e) {
            throw new IOException("SHA-256 is not available on this Java runtime.", e);
        }

        Path directory = Path.of(System.getProperty("java.io.tmpdir"), "aetherpanel-tailcat-0.8.0");
        Files.createDirectories(directory);
        String fileName = isWindows()
                ? "tailcat-" + hash.substring(0, 16) + ".exe"
                : "tailcat-" + hash.substring(0, 16);
        Path target = directory.resolve(fileName);
        if (!Files.isRegularFile(target) || Files.size(target) == 0) {
            Files.write(target, data, StandardOpenOption.CREATE,
                    StandardOpenOption.TRUNCATE_EXISTING, StandardOpenOption.WRITE);
        }
        if (!isWindows() && !target.toFile().canExecute()) {
            if (!target.toFile().setExecutable(true, false) && !target.toFile().canExecute()) {
                throw new IOException("Cannot make the bundled Tailcat runtime executable: " + target);
            }
        }
        return target.toString();
    }

    public CompletableFuture<String> ready() {
        return ready;
    }

    public boolean isAlive() {
        return process.isAlive();
    }

    private void readStderr() {
        try (BufferedReader reader = new BufferedReader(new InputStreamReader(
                process.getErrorStream(), StandardCharsets.UTF_8))) {
            String line;
            while ((line = reader.readLine()) != null) {
                recentOutput += "\n" + line;
                if (recentOutput.length() > 8000) {
                    recentOutput = recentOutput.substring(recentOutput.length() - 8000);
                }
                String address = parseForwardAddress(line);
                if (address != null) {
                    if (address.startsWith("127.0.0.1:")) {
                        ready.complete(address);
                    } else {
                        ready.completeExceptionally(new IOException(
                                "Tailcat forwarded on a non-loopback address: " + address));
                    }
                }
            }
        } catch (Exception e) {
            if (!closing.get()) {
                ready.completeExceptionally(e);
            }
        }
    }

    static String parseForwardAddress(String line) {
        Matcher matcher = FORWARDING.matcher(line);
        return matcher.find() ? matcher.group(1) : null;
    }

    static String portMapping(int port) {
        if (port < 1 || port > 65535) {
            throw new IllegalArgumentException("Invalid Minecraft server port: " + port);
        }
        return "0:" + port;
    }

    private void drainStdout() {
        try (BufferedReader reader = new BufferedReader(new InputStreamReader(
                process.getInputStream(), StandardCharsets.UTF_8))) {
            while (reader.readLine() != null) {
                // Tailcat forward normally writes status to stderr; drain stdout to avoid blocking it.
            }
        } catch (IOException ignored) {
            // The process exit handler reports an unexpected exit.
        }
    }

    private String formatOutput() {
        return recentOutput.isBlank() ? "" : "\n" + recentOutput;
    }

    @Override
    public void close() {
        if (!closing.compareAndSet(false, true)) {
            return;
        }
        try {
            process.getOutputStream().close();
            if (!process.waitFor(3, TimeUnit.SECONDS)) {
                process.destroy();
                if (!process.waitFor(2, TimeUnit.SECONDS)) {
                    process.destroyForcibly();
                }
            }
        } catch (InterruptedException e) {
            process.destroyForcibly();
            Thread.currentThread().interrupt();
        } catch (IOException e) {
            process.destroyForcibly();
        }
    }
}
