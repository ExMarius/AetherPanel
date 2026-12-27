package com.aetherpanel.community;

import io.netty.bootstrap.ServerBootstrap;
import io.netty.channel.Channel;
import io.netty.channel.ChannelException;
import io.netty.channel.ChannelFuture;
import io.netty.channel.ChannelInitializer;
import io.netty.channel.ChannelOption;
import io.netty.channel.ChannelPipeline;
import io.netty.channel.nio.NioEventLoopGroup;
import io.netty.channel.socket.nio.NioServerSocketChannel;
import io.netty.handler.timeout.ReadTimeoutHandler;
import net.minecraft.network.ClientConnection;
import net.minecraft.network.NetworkSide;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.ServerNetworkIo;
import net.minecraft.server.network.ServerHandshakeNetworkHandler;

import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * A loopback-only TCP listener for the integrated server's normal network stack.
 *
 * <p>The vanilla {@code ServerNetworkIo.stop()} closes every channel, including
 * its in-memory single-player connection. This class owns just one Netty server
 * channel so stopping WebRTC hosting cannot close the local world or an
 * existing LAN listener.</p>
 */
final class CommunityWorldListener implements AutoCloseable {
    private final ChannelFuture listener;
    private final AtomicBoolean closed = new AtomicBoolean();

    CommunityWorldListener(MinecraftServer server, int requestedPort) throws IOException {
        NioEventLoopGroup eventLoop = ServerNetworkIo.DEFAULT_CHANNEL.get();
        ChannelFuture created = new ServerBootstrap()
                .group(eventLoop)
                .channel(NioServerSocketChannel.class)
                .childHandler(new ChannelInitializer<Channel>() {
                    @Override
                    protected void initChannel(Channel channel) {
                        try {
                            channel.config().setOption(ChannelOption.TCP_NODELAY, true);
                        } catch (ChannelException ignored) {
                            // The connection can still use the default TCP options.
                        }
                        ChannelPipeline pipeline = channel.pipeline();
                        pipeline.addLast("timeout", new ReadTimeoutHandler(30));
                        ClientConnection.addHandlers(pipeline, NetworkSide.SERVERBOUND, false, null);
                        ClientConnection connection = new ClientConnection(NetworkSide.SERVERBOUND);
                        server.getNetworkIo().getConnections().add(connection);
                        connection.addFlowControlHandler(pipeline);
                        connection.setInitialPacketListener(
                                new ServerHandshakeNetworkHandler(server, connection));
                    }
                })
                .localAddress(new InetSocketAddress(InetAddress.getLoopbackAddress(), requestedPort))
                .bind();
        listener = created;
        created.syncUninterruptibly();
        if (!created.isSuccess()) {
            Throwable cause = created.cause();
            throw new IOException("Cannot bind the community world to loopback", cause);
        }
    }

    int port() {
        return ((InetSocketAddress) listener.channel().localAddress()).getPort();
    }

    @Override
    public void close() {
        if (!closed.compareAndSet(false, true)) {
            return;
        }
        listener.channel().close().syncUninterruptibly();
    }
}
