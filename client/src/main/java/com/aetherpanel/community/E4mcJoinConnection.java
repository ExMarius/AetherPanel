package com.aetherpanel.community;

import java.io.IOException;
import java.net.Socket;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.Consumer;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * Second join fallback: the game rides the public e4mc relay. The host panel
 * asks a relay for a tunnel to the listed server and hands this player the
 * assigned domain over the encrypted signaling channel; the local proxy then
 * connects to the relay's public port and presents that domain in the
 * handshake, which is how the relay routes the connection to the host.
 *
 * Nothing here is installed on the friend's side beyond this mod: vanilla
 * Minecraft traffic, carried by a relay neither endpoint controls. The
 * domain is a capability (anyone holding it can try to join), so it travels
 * only inside the encrypted NIP-44 signaling and is never printed.
 */
final class E4mcJoinConnection implements JoinConnection {
    private static final Logger LOGGER = LoggerFactory.getLogger(E4mcJoinConnection.class);
    private final NostrProtocol.Identity identity;
    private final NostrRelay relay;
    private final CommunityServer server;
    private final String session = NostrProtocol.newSession();
    private final CompletableFuture<Integer> ready = new CompletableFuture<>();
    private final Consumer<Throwable> errorListener;
    private final AtomicBoolean closed = new AtomicBoolean();
    private final AtomicBoolean failed = new AtomicBoolean();
    private volatile E4mcProxy proxy;
    private volatile String domain;
    private volatile ScheduledExecutorService openRetryScheduler;
    private final AtomicInteger openAttempts = new AtomicInteger();
    private volatile String closeReason = "unspecified";

    E4mcJoinConnection(NostrProtocol.Identity identity, NostrRelay relay,
                       CommunityServer server, Consumer<Throwable> errorListener) {
        this.identity = identity;
        this.relay = relay;
        this.server = server;
        this.errorListener = errorListener;
        // Ask the host for the relay domain only after a relay confirmed the
        // subscription to our own topic, so the answer cannot be sent while
        // nobody is listening.
        relay.selfSubscribed().whenComplete((ignored, error) -> {
            if (closed.get()) {
                return;
            }
            sendOpen();
            startOpenRetries();
        });
    }

    @Override
    public CompletableFuture<Integer> ready() {
        return ready;
    }

    String session() {
        return session;
    }

    /** The relay domain this leg connected through, once known. */
    String domain() {
        return domain;
    }

    /** Why this leg closed, in player-readable form (host refusal or local error). */
    String closeReason() {
        return closeReason;
    }

    @Override
    public boolean isClosed() {
        return closed.get();
    }

    private void sendOpen() {
        if (closed.get() || failed.get()) {
            return;
        }
        try {
            send(NostrProtocol.Message.control("e4mc_open", identity.publicKey(),
                    server.hostKey(), session).withServer(server.id()));
        } catch (RuntimeException e) {
            fail(e);
        }
    }

    /**
     * A single open request can be lost between relays (the host subscribes
     * per relay and any hop can drop it), which used to leave this leg dead
     * and silent: the join then burned the whole answer timeout. Re-ask
     * every few seconds until the host answers; the host coalesces repeat
     * opens onto its single cached tunnel.
     */
    private void startOpenRetries() {
        if (closed.get()) {
            return;
        }
        ScheduledExecutorService scheduler = Executors.newSingleThreadScheduledExecutor(runnable -> {
            Thread thread = new Thread(runnable, "aether-e4mc-retry");
            thread.setDaemon(true);
            return thread;
        });
        openRetryScheduler = scheduler;
        scheduler.scheduleWithFixedDelay(() -> {
            if (closed.get() || failed.get() || proxy != null || domain != null
                    || openAttempts.incrementAndGet() >= 8) {
                stopOpenRetries();
                return;
            }
            sendOpen();
        }, 2_500, 2_500, TimeUnit.MILLISECONDS);
    }

    private void stopOpenRetries() {
        ScheduledExecutorService scheduler = openRetryScheduler;
        if (scheduler != null) {
            scheduler.shutdownNow();
        }
    }

    @Override
    public void handleSignal(NostrProtocol.Message message) {
        if (closed.get() || message == null || !server.hostKey().equals(message.from())
                || !identity.publicKey().equals(message.to())
                || !session.equals(message.session())) {
            return;
        }
        switch (message.type()) {
            case "e4mc_domain" -> openProxy(message.name());
            case "bye" -> {
                closeReason = CommunityClientConnection.describeHostReason(message.reason());
                close();
            }
            default -> {
                // Ignore unrelated messages.
            }
        }
    }

    private void openProxy(String domain) {
        if (closed.get() || proxy != null) {
            return;
        }
        stopOpenRetries();
        if (domain == null || domain.isBlank()) {
            fail(new IOException("The host sent no e4mc relay domain"));
            return;
        }
        this.domain = domain;
        Thread opener = new Thread(() -> {
            try {
                // Prove the relay's guest port answers before reporting the
                // join ready: if it does not, readiness must fail here so the
                // caller can fall through to the relay-stream transport
                // instead of handing the game a dead loopback port.
                try (Socket probe = E4mcProxy.connectRelay(domain)) {
                    // Reachable: fall through and open the real proxy below.
                }
                E4mcProxy created = new E4mcProxy(domain);
                proxy = created;
                if (closed.get() || !ready.complete(created.port())) {
                    created.close();
                }
            } catch (IOException | RuntimeException e) {
                fail(e);
            }
        }, "aether-e4mc-open");
        opener.setDaemon(true);
        opener.start();
    }

    private void send(NostrProtocol.Message message) {
        if (closed.get()) {
            return;
        }
        NostrProtocol.Event event = NostrProtocol.signDirect(identity,
                NostrProtocol.selfTopic(server.hostKey()), server.hostKey(), message.toJsonString());
        relay.publish(event);
    }

    private void fail(Throwable error) {
        if (!failed.compareAndSet(false, true)) {
            return;
        }
        closeReason = error == null ? "unknown error" : error.toString();
        LOGGER.warn("E4mc relay connection failed for session " + session, error);
        ready.completeExceptionally(error);
        if (errorListener != null) {
            errorListener.accept(error);
        }
        close();
    }

    @Override
    public void close() {
        stopOpenRetries();
        if (closed.get()) {
            return;
        }
        if (!failed.get()) {
            try {
                send(NostrProtocol.Message.control("bye", identity.publicKey(),
                        server.hostKey(), session));
            } catch (RuntimeException ignored) {
            }
        }
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        if ("unspecified".equals(closeReason)) {
            closeReason = "local close";
        }
        LOGGER.info("Closing e4mc relay connection for session {}; reason={}", session, closeReason);
        E4mcProxy currentProxy = proxy;
        if (currentProxy != null) {
            currentProxy.close();
        }
        ready.completeExceptionally(new IOException("E4mc relay connection closed (" + closeReason + ")"));
    }
}
