package main

import (
	"bytes"
	"testing"

	"github.com/df-mc/goleveldb/leveldb"
	"github.com/sandertv/gophertunnel/minecraft/nbt"
)

func diskBlock(t *testing.T, name string, state, version int32) []byte {
	t.Helper()
	data, err := nbt.MarshalEncoding(map[string]any{"name": name, "version": version, "states": map[string]any{"variant": state}}, nbt.LittleEndian)
	if err != nil {
		t.Fatal(err)
	}
	return data
}

func singleBiome(id uint32) []byte {
	data := append(make([]byte, 512), 1)
	data = le.AppendUint32(data, id)
	return append(data, bytes.Repeat([]byte{0xff}, 23)...)
}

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
			if err := db.Put(key(x, z, 0x2c), []byte{42}, nil); err != nil {
				t.Fatal(err)
			}
			if err := db.Put(key(x, z, 0x2b), singleBiome(1), nil); err != nil {
				t.Fatal(err)
			}
			if err := db.Put(append(key(x, z, 0x2f), 0xfc), append([]byte{9, 1, 0xfc, 0}, diskBlock(t, "minecraft:bedrock", 0, 38)...), nil); err != nil {
				t.Fatal(err)
			}
		}
	}
	before, err := digest(db, r)
	if err != nil || len(before) != 1 {
		t.Fatalf("sample: %v %v", before, err)
	}
	if err := db.Put(append(key(0, 0, 0x2f), 0xfc), append([]byte{9, 1, 0xfc, 0}, diskBlock(t, "minecraft:bedrock", 1, 38)...), nil); err != nil {
		t.Fatal(err)
	}
	after, err := digest(db, r)
	if err != nil || len(after) != 1 || before[0] == after[0] {
		t.Fatalf("changed sample: %v %v", after, err)
	}
	if _, err := digest(db, request{Width: 3}); err != nil {
		t.Fatal(err)
	}
	if err := db.Delete(key(1, 1, 0x2c), nil); err != nil {
		t.Fatal(err)
	}
	if _, err = digest(db, r); err != nil {
		t.Fatalf("non-sample column was required for parity: %v", err)
	}
	if _, err = digest(db, request{Width: 3}); err == nil {
		t.Fatal("accepted a stored column missing its version")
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

// Equal decoded terrain may differ in height maps, palette order, padding, metadata and empty layers.
func TestCanonicalColumn(t *testing.T) {
	db, err := leveldb.OpenFile(t.TempDir(), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()
	hash := func(data, biomes []byte) string {
		if err := db.Put(append(key(0, 0, 0x2f), 0xfc), data, nil); err != nil {
			t.Fatal(err)
		}
		h, err := columnHash(db, 0, 0, biomes)
		if err != nil {
			t.Fatal(err)
		}
		return h
	}
	bedrock := diskBlock(t, "minecraft:bedrock", 0, 10)
	original := append([]byte{9, 1, 0xfc, 0}, bedrock...)
	want := hash(original, singleBiome(1))
	// 3-bit packing leaves two padding bits on every word.
	reordered := []byte{9, 2, 0xfc, 6}
	for range 410 {
		reordered = le.AppendUint32(reordered, 0xc9249249)
	}
	reordered = le.AppendUint32(reordered, 2)
	reordered = append(reordered, diskBlock(t, "minecraft:barrier", 0, 1)...)
	reordered = append(reordered, diskBlock(t, "minecraft:bedrock", 0, 11)...)
	reordered = append(reordered, 0)
	reordered = append(reordered, diskBlock(t, "minecraft:air", 0, 3)...)
	biomes := bytes.Repeat([]byte{42}, 512)
	for range 24 {
		biomes = append(biomes, 1, 1, 0, 0, 0)
	}
	if hash(reordered, biomes) != want {
		t.Fatal("storage details changed terrain hash")
	}
	if hash(original, singleBiome(3)) == want {
		t.Fatal("different biome matched")
	}
	changed := append([]byte{9, 1, 0xfc, 0}, diskBlock(t, "minecraft:bedrock", 1, 10)...)
	if hash(changed, biomes) == want {
		t.Fatal("different state matched")
	}
	fluid := append([]byte{9, 2, 0xfc, 0}, bedrock...)
	fluid = append(fluid, 0)
	fluid = append(fluid, diskBlock(t, "minecraft:water", 0, 3)...)
	if hash(fluid, biomes) == want {
		t.Fatal("lost second storage layer")
	}
	if _, err = columnHash(db, 0, 0, singleBiome(1)[:520]); err == nil {
		t.Fatal("accepted incomplete biome data")
	}
}
