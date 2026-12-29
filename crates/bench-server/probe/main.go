// The probe keeps Bedrock protocol and LevelDB work outside the measured process.
package main

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"sync"
	"time"

	"github.com/df-mc/go-nethernet/endpoint"
	"github.com/sandertv/gophertunnel/minecraft"
	"github.com/sandertv/gophertunnel/minecraft/protocol"
	"github.com/sandertv/gophertunnel/minecraft/protocol/login"
	"github.com/sandertv/gophertunnel/minecraft/protocol/packet"
)

type target struct {
	Name         string
	X, Z, Radius int32
}

type delivery struct {
	Chunks int
	Bytes  int
}

// The receiver only needs the local player identity and the packet stream.
type stream interface {
	GameData() minecraft.GameData
	ReadPacket() (packet.Packet, error)
	WritePacket(packet.Packet) error
}

// Only first receipts inside the assigned square advance the finish line.
func (t target) receive(conn stream, done chan<- delivery) error {
	seen := map[protocol.ChunkPos]bool{}
	pending := map[protocol.SubChunkPos]bool{}
	sent := false
	var total delivery
	for {
		p, err := conn.ReadPacket()
		if err != nil {
			return err
		}
		switch v := p.(type) {
		case *packet.MovePlayer:
			if v.Mode == packet.MoveModeTeleport && v.EntityRuntimeID == conn.GameData().EntityRuntimeID {
				flags := protocol.NewInputFlags(packet.InputFlagCount)
				flags.Set(packet.InputFlagHandledTeleport)
				if err := conn.WritePacket(&packet.PlayerAuthInput{InputData: flags, Position: v.Position, Tick: v.Tick, InputMode: packet.InputModeMouse}); err != nil {
					return err
				}
			}
		case *packet.LevelChunk:
			x, z := v.Position[0]-t.X, v.Position[1]-t.Z
			if v.Dimension != 0 || x < -t.Radius || x > t.Radius || z < -t.Radius || z > t.Radius || len(v.RawPayload) == 0 || seen[v.Position] {
				continue
			}
			seen[v.Position] = true
			total.Chunks++
			total.Bytes += len(v.RawPayload)
			if limit, ok := v.SubChunkLimit.Value(); ok {
				if limit == -1 {
					limit = 24
				}
				if limit < 1 || limit > 24 {
					return fmt.Errorf("invalid subchunk limit %d", limit)
				}
				request := &packet.SubChunkRequest{Position: protocol.SubChunkPos{v.Position[0], 0, v.Position[1]}}
				for y := int32(-4); y < limit-4; y++ {
					request.Offsets = append(request.Offsets, protocol.SubChunkOffset{0, int8(y), 0})
					pending[protocol.SubChunkPos{v.Position[0], y, v.Position[1]}] = true
				}
				if err := conn.WritePacket(request); err != nil {
					return err
				}
			} else if v.SubChunkCount == 0 {
				return fmt.Errorf("empty column at %v", v.Position)
			}
		case *packet.SubChunk:
			if v.Dimension != 0 {
				continue
			}
			for _, entry := range v.SubChunkEntries {
				pos := v.Position
				for i, delta := range entry.Offset {
					pos[i] += int32(delta)
				}
				if !pending[pos] {
					continue
				}
				payload, _ := entry.RawPayload.Value()
				if entry.Result != protocol.SubChunkResultSuccessAllAir && (entry.Result != protocol.SubChunkResultSuccess || len(payload) == 0) {
					return fmt.Errorf("subchunk %v failed, result %d", pos, entry.Result)
				}
				delete(pending, pos)
				total.Bytes += len(payload)
			}
		}
		if !sent && total.Chunks == int((2*t.Radius+1)*(2*t.Radius+1)) && len(pending) == 0 {
			done <- total
			sent = true
		}
	}
}

// Keep every connection live until the parent has sampled the last server tick.
func clients(port uint16, targets []target) error {
	ctx, cancel := context.WithCancel(context.Background())

	n := len(targets)
	errs := make(chan error, n)
	done := make(chan delivery, n)
	ready := make(chan struct{}, n)
	pace := time.NewTicker(2 * time.Second)
	defer pace.Stop()
	var wg sync.WaitGroup
	defer wg.Wait()
	defer cancel()
	// Unastar admits 16 offers per address in 30 seconds. Joins precede measurement.
	for i, t := range targets {
		if i > 0 {
			select {
			case err := <-errs:
				return err
			case <-pace.C:
			}
		}
		wg.Go(func() {
			join, stop := context.WithTimeout(ctx, 90*time.Second)
			defer stop()
			dialer := minecraft.Dialer{IdentityData: login.IdentityData{DisplayName: t.Name}}
			conn, err := dialer.DialContextNetwork(join, minecraft.NetherNet{Signaling: endpoint.NewClient()}, fmt.Sprintf("http://127.0.0.1:%d", port))
			if err == nil {
				defer conn.Close()
				context.AfterFunc(ctx, func() { conn.Close() })
				err = conn.DoSpawnContext(join)
			}
			if err == nil {
				ready <- struct{}{}
				err = t.receive(conn, done)
			}
			errs <- fmt.Errorf("%s: %w", t.Name, err)
		})
	}
	for range n {
		select {
		case err := <-errs:
			return err
		case <-ready:
		}
	}
	fmt.Println("ready")
	var total delivery
	for range n {
		select {
		case err := <-errs:
			return err
		case d := <-done:
			total.Bytes += d.Bytes
			total.Chunks += d.Chunks
		}
	}
	if err := json.NewEncoder(os.Stdout).Encode(total); err != nil {
		return err
	}
	var end string
	_, err := fmt.Fscan(os.Stdin, &end)
	return err
}

type request struct {
	Port                        uint16
	Targets                     []target
	Database                    string
	Width, SampleWidth, Samples int
	CenterX, CenterZ            int
	Min, Max                    [3]int
}

// A single JSON request chooses live clients or an offline world inspection.
func run() error {
	var r request
	if err := json.NewDecoder(os.Stdin).Decode(&r); err != nil {
		return err
	}
	if r.Port != 0 {
		return clients(r.Port, r.Targets)
	}
	return inspect(r)
}

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
