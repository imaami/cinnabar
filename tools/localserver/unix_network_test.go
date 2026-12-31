package main

import (
	"bufio"
	"bytes"
	"context"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/sandertv/gophertunnel/minecraft"
	"github.com/sandertv/gophertunnel/minecraft/protocol/login"
)

func TestUnixSocketLocalServerJoin(t *testing.T) {
	dir := t.TempDir()
	sock := filepath.Join(dir, "server.sock")

	stdinR, stdinW := io.Pipe()
	stdoutR, stdoutW := io.Pipe()
	var stderr bytes.Buffer

	done := make(chan error, 1)
	go func() {
		done <- run(
			[]string{
				"-dir", filepath.Join(dir, "world"),
				"-addr", unixTargetPrefix + sock,
				"-generator", "hills",
				"-starter-kit",
				"-chunk-workers", "1",
			},
			stdinR, stdoutW, &stderr,
		)
	}()

	readyCh := make(chan string, 1)
	go func() {
		line, _ := bufio.NewReader(stdoutR).ReadString('\n')
		readyCh <- line
	}()

	select {
	case line := <-readyCh:
		if line != "ready\n" {
			t.Fatalf("unexpected stdout line %q (stderr: %s)", line, stderr.String())
		}
	case err := <-done:
		t.Fatalf("server exited before ready: %v (stderr: %s)", err, stderr.String())
	case <-time.After(15 * time.Second):
		t.Fatalf("timed out waiting for ready (stderr: %s)", stderr.String())
	}

	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	conn, err := (minecraft.Dialer{
		IdentityData: login.IdentityData{DisplayName: "THEA1200Test"},
		ErrorLog:     slog.New(slog.DiscardHandler),
	}).DialContextNetwork(ctx, unixLocalNetwork{}, sock)
	if err != nil {
		t.Fatalf("DialContextNetwork(unix) error = %v (stderr: %s)", err, stderr.String())
	}
	if err := conn.DoSpawnContext(ctx); err != nil {
		_ = conn.Close()
		t.Fatalf("DoSpawnContext(unix) error = %v (stderr: %s)", err, stderr.String())
	}
	_ = conn.Close()

	_, _ = io.WriteString(stdinW, "stop\n")
	_ = stdinW.Close()

	select {
	case err := <-done:
		if err != nil {
			t.Fatalf("server shutdown error = %v (stderr: %s)", err, stderr.String())
		}
	case <-time.After(10 * time.Second):
		t.Fatal("timed out waiting for localserver shutdown")
	}
	if _, err := os.Lstat(sock); !os.IsNotExist(err) {
		t.Fatalf("expected unix socket %q to be unlinked after shutdown, lstat err = %v", sock, err)
	}
}
