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

// unixServer is a local server running in this process behind a Unix socket.
type unixServer struct {
	t      *testing.T
	sock   string
	stdin  *io.PipeWriter
	done   chan error
	stderr *bytes.Buffer
}

// startUnixServer runs the server over dir's world until stop, or the end of the test.
func startUnixServer(t *testing.T, dir string, args ...string) *unixServer {
	t.Helper()
	stdinR, stdinW := io.Pipe()
	stdoutR, stdoutW := io.Pipe()
	done := make(chan error, 1)
	s := &unixServer{
		t: t, sock: filepath.Join(t.TempDir(), "server.sock"),
		stdin: stdinW, done: done, stderr: &bytes.Buffer{},
	}
	args = append([]string{
		"-dir", dir, "-addr", unixTargetPrefix + s.sock, "-generator", "hills", "-chunk-workers", "1",
	}, args...)
	go func() { done <- run(args, stdinR, stdoutW, s.stderr) }()

	readyCh := make(chan string, 1)
	go func() {
		line, _ := bufio.NewReader(stdoutR).ReadString('\n')
		readyCh <- line
	}()
	select {
	case line := <-readyCh:
		if line != "ready\n" {
			t.Fatalf("unexpected stdout line %q (stderr: %s)", line, s.stderr.String())
		}
	case err := <-done:
		t.Fatalf("server exited before ready: %v (stderr: %s)", err, s.stderr.String())
	case <-time.After(15 * time.Second):
		t.Fatalf("timed out waiting for ready (stderr: %s)", s.stderr.String())
	}
	t.Cleanup(s.stop)
	return s
}

// join spawns a client that is disconnected at the end of the test.
func (s *unixServer) join(ctx context.Context) *minecraft.Conn {
	s.t.Helper()
	conn, err := (minecraft.Dialer{
		IdentityData: login.IdentityData{DisplayName: "THEA1200Test"},
		ErrorLog:     slog.New(slog.DiscardHandler),
	}).DialContextNetwork(ctx, unixLocalNetwork{}, s.sock)
	if err != nil {
		s.t.Fatalf("DialContextNetwork(unix) error = %v (stderr: %s)", err, s.stderr.String())
	}
	s.t.Cleanup(func() { _ = conn.Close() })
	if err := conn.DoSpawnContext(ctx); err != nil {
		s.t.Fatalf("DoSpawnContext(unix) error = %v (stderr: %s)", err, s.stderr.String())
	}
	return conn
}

// control sends one line of the stdin protocol.
func (s *unixServer) control(line string) {
	_, _ = io.WriteString(s.stdin, line+"\n")
}

// stop shuts the server down cleanly. Later calls do nothing.
func (s *unixServer) stop() {
	s.t.Helper()
	if s.done == nil {
		return
	}
	done := s.done
	s.done = nil
	s.control("stop")
	_ = s.stdin.Close()
	select {
	case err := <-done:
		if err != nil {
			s.t.Fatalf("server shutdown error = %v (stderr: %s)", err, s.stderr.String())
		}
	case <-time.After(10 * time.Second):
		s.t.Fatal("timed out waiting for localserver shutdown")
	}
}

func TestUnixSocketLocalServerJoin(t *testing.T) {
	s := startUnixServer(t, filepath.Join(t.TempDir(), "world"), "-starter-kit")
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	_ = s.join(ctx).Close()
	s.stop()
	if _, err := os.Lstat(s.sock); !os.IsNotExist(err) {
		t.Fatalf("expected unix socket %q to be unlinked after shutdown, lstat err = %v", s.sock, err)
	}
}
