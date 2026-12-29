package main

import (
	"testing"

	"github.com/df-mc/goleveldb/leveldb"
	"github.com/sandertv/gophertunnel/minecraft/nbt"
)

// The stored stream needs every column. Generation needs its full parity sample.
func TestIndependentSample(t *testing.T) {
	db, err := leveldb.OpenFile(t.TempDir(), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	r := request{Width: 3, SampleWidth: 1, Samples: 1}
	for x := -1; x <= 1; x++ {
		for z := -1; z <= 1; z++ {
			if err := db.Put(key(x, z, 0x2b), make([]byte, 512), nil); err != nil {
				t.Fatal(err)
			}
			if err := db.Put(append(key(x, z, 0x2f), 0xfc), []byte{1}, nil); err != nil {
				t.Fatal(err)
			}
		}
	}
	before, err := digest(db, r)
	if err != nil || len(before) != 1 {
		t.Fatalf("sample: %v %v", before, err)
	}
	if err := db.Put(append(key(0, 0, 0x2f), 0xfc), []byte{2}, nil); err != nil {
		t.Fatal(err)
	}
	after, err := digest(db, r)
	if err != nil || len(after) != 1 || before[0] == after[0] {
		t.Fatalf("changed sample: %v %v", after, err)
	}
	if err := db.Delete(key(1, 1, 0x2b), nil); err != nil {
		t.Fatal(err)
	}
	if _, err = digest(db, r); err != nil {
		t.Fatalf("non-sample column was required for parity: %v", err)
	}
	if _, err = digest(db, request{Width: 3}); err == nil {
		t.Fatal("accepted a missing stored column")
	}
	if err := db.Delete(key(0, 0, 0x2b), nil); err != nil {
		t.Fatal(err)
	}
	if _, err = digest(db, r); err == nil {
		t.Fatal("accepted missing terrain in the parity sample")
	}
}

// One charge cell survives and the adjacent one is destroyed.
func TestBlastCensus(t *testing.T) {
	db, err := leveldb.OpenFile(t.TempDir(), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	data := append([]byte{9, 1, 0, 2}, make([]byte, 512)...)
	data[4] = 1
	data = le.AppendUint32(data, 2)
	for _, name := range []string{"minecraft:air", "minecraft:tnt"} {
		entry, err := nbt.MarshalEncoding(map[string]any{"name": name, "states": map[string]any{}}, nbt.LittleEndian)
		if err != nil {
			t.Fatal(err)
		}
		data = append(data, entry...)
	}
	if _, err := layer(data[:len(data)-1]); err == nil {
		t.Fatal("accepted a truncated palette")
	}
	if err := db.Put(append(key(0, 0, 0x2f), 0), data, nil); err != nil {
		t.Fatal(err)
	}
	result, err := blast(db, request{Max: [3]int{0, 2, 0}})
	if err != nil || result["leftover_tnt"] != 1 || result["blocks_destroyed"] != 1 || result["chunks_modified"] != 1 {
		t.Fatalf("blast census: %v %v", result, err)
	}
}
