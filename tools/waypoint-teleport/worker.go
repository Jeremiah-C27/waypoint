package main

import (
	"bufio"
	"context"
	"encoding/json"
	"os"
	"sync"
	"time"
)

type handshakeFailure struct {
	error
	report handshakeReport
}

func handshakeTimeout(err error) bool {
	return err == errHandshake || err == errHandshakeReplyOnly || err == errHandshakeChanged
}

// The adapter worker can create one tunnel. All sign-in and site access
// remains in the unprivileged process. Pipe EOF owns the adapter lifetime.
type worker struct {
	toChild   *os.File
	inbox     chan adapterReply
	done      chan struct{}
	childEnds func()
}

func startWorker(ctx context.Context) (*worker, error) {
	read, send, err := os.Pipe()
	if err != nil {
		return nil, errApproval
	}
	recv, write, err := os.Pipe()
	if err != nil {
		read.Close()
		send.Close()
		return nil, errApproval
	}
	release := sync.OnceFunc(func() { read.Close(); write.Close() })
	wait, err := startElevated(read, write)
	if err != nil {
		send.Close()
		recv.Close()
		release()
		return nil, errApproval
	}
	w := &worker{toChild: send, inbox: make(chan adapterReply, 3), done: make(chan struct{}), childEnds: release}
	go func() {
		wait()
		release()
		close(w.done)
	}()
	go func() {
		defer recv.Close()
		defer close(w.inbox)
		reader := bufio.NewScanner(recv)
		reader.Buffer(make([]byte, 4096), 1<<20)
		for reader.Scan() {
			var msg adapterReply
			if json.Unmarshal(reader.Bytes(), &msg) != nil {
				return
			}
			select {
			case w.inbox <- msg:
			case <-ctx.Done():
				return
			}
		}
	}()
	if _, err = w.receive(ctx, "ready", 90*time.Second); err != nil {
		w.close()
		return nil, errApproval
	}
	release()
	return w, nil
}

func (w *worker) receive(ctx context.Context, expected string, timeout time.Duration) (adapterReply, error) {
	select {
	case response, ok := <-w.inbox:
		if !ok {
			return adapterReply{}, errDropped
		}
		if response.State == "error" {
			for _, err := range []error{errBusy, errProtocol, errApproval, errDriver, errRoute, errConflict, errNat, errHandshake, errHandshakeReplyOnly, errHandshakeChanged, errAdapter, errDropped} {
				if response.Error == err.Error() {
					if handshakeTimeout(err) && response.WireGuard != nil {
						return adapterReply{}, &handshakeFailure{err, *response.WireGuard}
					}
					return adapterReply{}, err
				}
			}
			return adapterReply{}, errAdapter
		}
		if response.State != expected {
			return adapterReply{}, errProtocol
		}
		return response, nil
	case <-ctx.Done():
		return adapterReply{}, errDropped
	case <-time.After(timeout):
		return adapterReply{}, errDropped
	}
}

func (w *worker) exchange(ctx context.Context, cmd adapterCommand, state string, timeout time.Duration) (adapterReply, error) {
	if json.NewEncoder(w.toChild).Encode(cmd) != nil {
		select {
		case msg := <-w.inbox:
			// A live conflict can stop the worker before the next status request.
			if msg.State == "error" {
				switch msg.Error {
				case errRoute.Error():
					return adapterReply{}, errRoute
				case errConflict.Error():
					return adapterReply{}, errConflict
				}
			}
		default:
		}
		return adapterReply{}, errDropped
	}
	return w.receive(ctx, state, timeout)
}

func (w *worker) close() bool {
	w.toChild.Close()
	w.childEnds()
	select {
	case <-w.done:
		return true
	case <-time.After(8 * time.Second):
		return false
	}
}
