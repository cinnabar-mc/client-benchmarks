package main

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"testing"

	"github.com/df-mc/goleveldb/leveldb"
	"github.com/df-mc/goleveldb/leveldb/journal"
	"github.com/df-mc/goleveldb/leveldb/util"
)

func journalBytes(t *testing.T, records ...[]byte) []byte {
	t.Helper()
	var buf bytes.Buffer
	writer := journal.NewWriter(&buf)
	for _, data := range records {
		w, err := writer.Next()
		if err != nil {
			t.Fatal(err)
		}
		if _, err := w.Write(data); err != nil {
			t.Fatal(err)
		}
	}
	if err := writer.Close(); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

// Compaction can advance the manifest past the first sequence of a still-live BDS journal.
func TestCompactedJournal(t *testing.T) {
	dir := t.TempDir()
	db, err := leveldb.OpenFile(dir, nil)
	if err != nil {
		t.Fatal(err)
	}
	block := func(name string) []byte {
		return append([]byte{9, 1, 0, 0}, diskBlock(t, name, 0, 38)...)
	}
	sub := func(x int) []byte { return append(key(x, 0, 0x2f), 0) }
	for x := range 2 {
		if err := db.Put(sub(x), block("minecraft:tnt"), nil); err != nil {
			t.Fatal(err)
		}
	}
	if err := db.CompactRange(util.Range{}); err != nil {
		t.Fatal(err)
	}
	if err := db.Close(); err != nil {
		t.Fatal(err)
	}

	logs, err := filepath.Glob(filepath.Join(dir, "*.log"))
	if err != nil || len(logs) != 1 {
		t.Fatalf("journals: %v %v", logs, err)
	}
	var b leveldb.Batch
	b.Put(sub(0), block("minecraft:air"))
	b.Delete(sub(1))
	b.Put(sub(2), block("minecraft:air"))
	header := le.AppendUint32(le.AppendUint64(nil, 1), uint32(b.Len()))
	log := journalBytes(t, append(header, b.Dump()...))
	if err := os.WriteFile(logs[0], log, 0600); err != nil {
		t.Fatal(err)
	}
	if err := inspect(request{Database: dir, Min: [3]int{32, 0, 0}, Max: [3]int{32, 0, 0}}); err != nil {
		t.Fatal(err)
	}

	world, err := openWorld(dir)
	if err != nil {
		t.Fatal(err)
	}
	defer world.Close()
	count, err := blast(world, request{Max: [3]int{1, 0, 0}})
	if err != nil || count["leftover_tnt"] != 0 || count["blocks_destroyed"] != 1 {
		t.Fatalf("stale census: %v %v", count, err)
	}
	if _, err := world.Get(sub(1), nil); !errors.Is(err, leveldb.ErrNotFound) {
		t.Fatalf("tombstone ignored: %v", err)
	}
	if after, err := os.ReadFile(logs[0]); err != nil || !bytes.Equal(log, after) {
		t.Fatal("inspection changed the journal")
	}
}

func TestJournalRejectsCorruption(t *testing.T) {
	checksum := journalBytes(t, make([]byte, 12))
	checksum[0] ^= 1
	for name, data := range map[string][]byte{
		"checksum":          checksum,
		"header":            journalBytes(t, []byte{1}),
		"operation count":   journalBytes(t, le.AppendUint32(make([]byte, 8), 1)),
		"invalid operation": journalBytes(t, append(make([]byte, 12), 2)),
	} {
		t.Run(name, func(t *testing.T) {
			store := &worldStore{writes: make(map[string][]byte)}
			if err := store.replay(bytes.NewReader(data)); err == nil {
				t.Fatal("ignored damaged journal")
			}
		})
	}
}

// A later fragmented record replaces the value even if its sequence is lower.
func TestJournalReplayOrder(t *testing.T) {
	key := []byte("changed")
	large := bytes.Repeat([]byte{5}, 70000)
	write := func(sequence uint64, value []byte) []byte {
		var b leveldb.Batch
		b.Put(key, value)
		b.Put([]byte("empty"), nil)
		header := le.AppendUint32(le.AppendUint64(nil, sequence), uint32(b.Len()))
		return append(header, b.Dump()...)
	}
	log := journalBytes(t, write(100, []byte("old")), write(1, large))
	store := &worldStore{writes: make(map[string][]byte)}
	if err := store.replay(bytes.NewReader(log)); err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(store.writes[string(key)], large) || store.writes["empty"] == nil {
		t.Fatal("lost a fragmented or empty value")
	}
	if err := store.replay(bytes.NewReader(log[:len(log)-1])); err == nil {
		t.Fatal("accepted a truncated journal")
	}
}
