package proxy

import (
	"context"
	"log/slog"
	"net"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/hashimthearab/rust-mcbe/core/internal/streamnet"
	"github.com/sandertv/gophertunnel/minecraft"
	"github.com/sandertv/gophertunnel/minecraft/protocol/login"
)

type testUnixListenNetwork struct {
	unixLocalNetwork
}

func (testUnixListenNetwork) Listen(address string) (minecraft.NetworkListener, error) {
	ln, err := net.Listen("unix", address)
	if err != nil {
		return nil, err
	}
	return &testUnixListener{Listener: ln}, nil
}

type testUnixListener struct {
	net.Listener
}

func (l *testUnixListener) Accept() (net.Conn, error) {
	raw, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	return &unixPacketConn{FramedConn: streamnet.NewFramedConn(raw)}, nil
}

func (*testUnixListener) ID() int64       { return 1 }
func (*testUnixListener) PongData([]byte) {}

func TestResolveUpstreamTargetUnix(t *testing.T) {
	logger := slog.New(slog.DiscardHandler)
	path := filepath.Join(t.TempDir(), "local.sock")

	target, err := resolveUpstreamTarget(t.Context(), "unix:"+path, nil, logger, nil, nil)
	if err != nil {
		t.Fatalf("resolveUpstreamTarget(unix) error = %v", err)
	}
	if target.address != path {
		t.Fatalf("target.address = %q, want %q", target.address, path)
	}
	if _, ok := target.network.(unixLocalNetwork); !ok {
		t.Fatalf("target.network = %T, want unixLocalNetwork", target.network)
	}

	if _, err := resolveUpstreamTarget(t.Context(), "unix:   ", nil, logger, nil, nil); err == nil {
		t.Fatal("expected empty unix target to fail")
	}
}

func TestUnixLocalNetworkMinecraftHandshake(t *testing.T) {
	sock := filepath.Join(t.TempDir(), "server.sock")
	defer os.Remove(sock)

	listener, err := (minecraft.ListenConfig{
		AuthenticationDisabled: true,
		ErrorLog:               slog.New(slog.DiscardHandler),
	}).ListenNetwork(testUnixListenNetwork{}, sock)
	if err != nil {
		t.Fatalf("ListenNetwork(unix) error = %v", err)
	}
	defer listener.Close()

	accepted := make(chan error, 1)
	go func() {
		conn, acceptErr := listener.Accept()
		if acceptErr != nil {
			accepted <- acceptErr
			return
		}
		defer conn.Close()
		mcConn := conn.(*minecraft.Conn)
		accepted <- mcConn.StartGame(minecraft.GameData{})
	}()

	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	target, err := resolveUpstreamTarget(ctx, "unix:"+sock, nil, slog.New(slog.DiscardHandler), nil, nil)
	if err != nil {
		t.Fatalf("resolveUpstreamTarget error = %v", err)
	}

	client, err := (minecraft.Dialer{
		IdentityData: login.IdentityData{DisplayName: "THEA1200"},
		ErrorLog:     slog.New(slog.DiscardHandler),
	}).DialContextNetwork(ctx, target.network, target.address)
	if err != nil {
		t.Fatalf("DialContextNetwork(unix) error = %v", err)
	}
	defer client.Close()
	if err := client.DoSpawnContext(ctx); err != nil {
		t.Fatalf("DoSpawnContext(unix) error = %v", err)
	}

	if err := <-accepted; err != nil {
		t.Fatalf("server StartGame error = %v", err)
	}
}
