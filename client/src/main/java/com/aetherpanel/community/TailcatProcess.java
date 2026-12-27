package com.aetherpanel.community;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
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

    public static TailcatProcess start(String invitation) throws IOException {
        String value = invitation.trim();
        if (value.length() < 12 || !value.startsWith("tc")
                || value.chars().anyMatch(ch -> Character.isWhitespace(ch))) {
            throw new IOException("Invalid Tailcat invitation. Copy the complete tc... address from AetherPanel.");
        }

        String executable = System.getenv("AETHER_TAILCAT");
        if (executable == null || executable.isBlank()) {
            executable = System.getProperty("os.name").toLowerCase(Locale.ROOT).contains("win")
                    ? "tailcat.exe" : "tailcat";
        }
        List<String> command = new ArrayList<>(List.of(
                executable,
                "--key=new",
                "forward",
                "--bind=127.0.0.1",
                value,
                "0:25565"));
        try {
            return new TailcatProcess(new ProcessBuilder(command).start());
        } catch (IOException e) {
            throw new IOException("Cannot start Tailcat CLI '" + executable
                    + "'. Install Tailcat or set AETHER_TAILCAT to its path.", e);
        }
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
