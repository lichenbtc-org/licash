package main

import (
	"bytes"
	"errors"
	"io"
	"math/big"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	curve "github.com/consensys/gnark-crypto/ecc/bls12-381"
	"github.com/consensys/gnark-crypto/ecc/bls12-381/fp"
	"github.com/consensys/gnark/backend/groth16/bls12-381/mpcsetup"
	gio "github.com/consensys/gnark/io"
)

// A Phase 1 transcript of one contribution on domain n.
func phase1Bytes(t *testing.T, n int) []byte {
	p := mpcsetup.NewPhase1(uint64(n))
	p.Contribute()
	var b bytes.Buffer
	if _, err := p.WriteTo(&b); err != nil {
		t.Fatal(err)
	}
	if int64(b.Len()) != phase1Size(int64(n)) {
		t.Fatalf("%d bytes", b.Len())
	}
	return b.Bytes()
}

func chunksOf(t *testing.T, points int) {
	old := mpcsetup.PointsPerChunk
	t.Cleanup(func() { mpcsetup.PointsPerChunk = old })
	mpcsetup.PointsPerChunk = points
}

func readBytes(t *testing.T, b []byte, n int) (*mpcsetup.Phase1, error) {
	path := filepath.Join(t.TempDir(), "phase1.bin")
	if err := os.WriteFile(path, b, 0o644); err != nil {
		t.Fatal(err)
	}
	return readPhase1(path, n)
}

// The reader gnark has: its decoder, one point at a time, from N to the
// challenge and the end.
func sequentially(b []byte, n int) (*mpcsetup.SrsCommons, error) {
	r := bytes.NewReader(b[3*proofSize:])
	dec := curve.NewDecoder(r)
	var got uint64
	if err := dec.Decode(&got); err != nil {
		return nil, err
	}
	c := new(mpcsetup.SrsCommons)
	c.G1.Tau = make([]curve.G1Affine, 2*n-1)
	c.G2.Tau = make([]curve.G2Affine, n)
	c.G1.BetaTau = make([]curve.G1Affine, n)
	c.G1.AlphaTau = make([]curve.G1Affine, n)
	_, _, c.G1.Tau[0], c.G2.Tau[0] = curve.Generators()
	refs := []any{&c.G2.Beta}
	for i := 1; i < len(c.G1.Tau); i++ {
		refs = append(refs, &c.G1.Tau[i])
	}
	for i := 1; i < n; i++ {
		refs = append(refs, &c.G2.Tau[i])
	}
	for _, s := range [][]curve.G1Affine{c.G1.BetaTau, c.G1.AlphaTau} {
		for i := range s {
			refs = append(refs, &s[i])
		}
	}
	for _, v := range refs {
		if err := dec.Decode(v); err != nil {
			return nil, err
		}
	}
	if _, _, err := gio.ReadBytesShort(r); err != nil {
		return nil, err
	}
	if r.Len() != 0 {
		return nil, errors.New("bytes past the transcript")
	}
	return c, nil
}

// Where each of Phase 1's arrays of points starts, and how many it has.
type array struct {
	name       string
	at         int
	count      int
	size       int
	outside    []byte
	notOnCurve []byte
}

func arrays(t *testing.T, n int) []array {
	stray1, stray2 := outsideG1(t), outsideG2(t)
	g1, g2 := stray1.Bytes(), stray2.Bytes()
	off1, off2 := offCurveG1(t), offCurveG2(t)
	beta := 3*proofSize + 8
	tau1 := beta + g2Size
	tau2 := tau1 + (2*n-2)*g1Size
	betaTau := tau2 + (n-1)*g2Size
	alphaTau := betaTau + n*g1Size
	return []array{
		{"[β]₂", beta, 1, g2Size, g2[:], off2},
		{"[τ]₁", tau1, 2*n - 2, g1Size, g1[:], off1},
		{"[τ]₂", tau2, n - 1, g2Size, g2[:], off2},
		{"[βτ]₁", betaTau, n, g1Size, g1[:], off1},
		{"[ατ]₁", alphaTau, n, g1Size, g1[:], off1},
	}
}

func offCurveG1(t *testing.T) []byte {
	for x := uint64(1); x < 100; x++ {
		var y2, b, fx fp.Element
		fx.SetUint64(x)
		b.SetUint64(4)
		y2.Square(&fx).Mul(&y2, &fx).Add(&y2, &b)
		if y2.Legendre() == -1 {
			p := make([]byte, g1Size)
			p[0], p[g1Size-1] = 0x80, byte(x)
			return p
		}
	}
	t.Fatal("every x on G1's curve")
	return nil
}

func offCurveG2(t *testing.T) []byte {
	for x := uint64(1); x < 100; x++ {
		var p curve.G2Affine
		p.X.A0.SetUint64(x)
		y2 := p.X
		y2.Square(&p.X).Mul(&y2, &p.X)
		b := p.X
		b.A0.SetUint64(4)
		b.A1.SetUint64(4)
		y2.Add(&y2, &b)
		if y2.Legendre() == -1 {
			q := make([]byte, g2Size)
			q[0], q[g2Size-1] = 0x80, byte(x)
			return q
		}
	}
	t.Fatal("every x on G2's curve")
	return nil
}

func with(b []byte, at int, p []byte) []byte {
	c := bytes.Clone(b)
	copy(c[at:], p)
	return c
}

func TestPhase1PointsMatchTheSequentialDecoder(t *testing.T) {
	const n = 64
	a := arrays(t, n)
	b := phase1Bytes(t, n)
	for _, i := range []int{1, 2} {
		zero := make([]byte, a[i].size)
		zero[0] = 0xc0
		b = with(b, a[i].at+7*a[i].size, zero)
	}
	want, err := sequentially(b, n)
	if err != nil {
		t.Fatal(err)
	}
	if !want.G1.Tau[8].IsInfinity() || !want.G2.Tau[8].IsInfinity() {
		t.Fatal("no point at infinity")
	}
	section := b[3*proofSize : len(b)-challenge]
	for _, chunk := range []int{1, 5, n - 1, 1 << 20} {
		chunksOf(t, chunk)
		var got mpcsetup.SrsCommons
		read, err := got.ReadFrom(bytes.NewReader(section))
		if err != nil || read != int64(len(section)) {
			t.Fatalf("chunks of %d: read %d of %d bytes: %v", chunk, read, len(section), err)
		}
		if !slices.Equal(got.G1.Tau, want.G1.Tau) || !slices.Equal(got.G2.Tau, want.G2.Tau) ||
			!slices.Equal(got.G1.BetaTau, want.G1.BetaTau) || !slices.Equal(got.G1.AlphaTau, want.G1.AlphaTau) ||
			got.G2.Beta != want.G2.Beta {
			t.Fatalf("chunks of %d: other points", chunk)
		}
		p, err := readBytes(t, b, n)
		if err != nil {
			t.Fatal(err)
		}
		var again bytes.Buffer
		if _, err := p.WriteTo(&again); err != nil || !bytes.Equal(again.Bytes(), b) {
			t.Fatalf("chunks of %d: another transcript: %v", chunk, err)
		}
	}
}

func TestEveryPointOfPhase1IsChecked(t *testing.T) {
	const n = 8
	b := phase1Bytes(t, n)
	for _, chunk := range []int{1, 3, 1 << 20} {
		chunksOf(t, chunk)
		for _, a := range arrays(t, n) {
			for i := range a.count {
				_, err := readBytes(t, with(b, a.at+i*a.size, a.outside), n)
				var r refusedErr
				if !errors.As(err, &r) || !strings.Contains(err.Error(), "subgroup check failed") {
					t.Fatalf("chunks of %d: %s %d: %v", chunk, a.name, i, err)
				}
			}
		}
	}
}

func TestAPointOfPhase1GnarkRefusesIsRefused(t *testing.T) {
	const n, chunk = 64, 5
	chunksOf(t, chunk)
	b := phase1Bytes(t, n)
	p := fp.Modulus()
	for _, a := range arrays(t, n) {
		i := min(12, a.count-1)
		at := a.at + i*a.size
		flagged := func(flag byte) []byte {
			q := bytes.Clone(b[at : at+a.size])
			q[0] = q[0]&0x1f | flag
			return q
		}
		cases := []struct {
			name, refusal string
			b             []byte
		}{
			{"outside the subgroup", "subgroup check failed", with(b, at, a.outside)},
			{"off the curve", "square root doesn't exist", with(b, at, a.notOnCurve)},
		}
		add := func(name, refusal string, point []byte) {
			cases = append(cases, struct {
				name, refusal string
				b             []byte
			}{name, refusal, with(b, at, point)})
		}
		xAtLeastP := func(half int) []byte {
			q := bytes.Clone(b[at : at+a.size])
			new(big.Int).Add(p, big.NewInt(1)).FillBytes(q[half*fp.Bytes : (half+1)*fp.Bytes])
			if half == 0 {
				q[0] |= 0x80
			}
			return q
		}
		for half := range a.size / fp.Bytes {
			add("x not canonical", "invalid fp.Element encoding", xAtLeastP(half))
		}
		add("uncompressed", "short buffer", flagged(0x00))
		add("uncompressed infinity", "short buffer", flagged(0x40))
		for _, mask := range []byte{0x20, 0x60, 0xe0} {
			add("an invalid mask", "invalid point encoding", flagged(mask))
		}
		add("infinity with an x", "invalid infinity point encoding", flagged(0xc0))

		var raw []byte
		if a.size == g1Size {
			var q curve.G1Affine
			if _, err := q.SetBytes(b[at : at+a.size]); err != nil {
				t.Fatal(err)
			}
			r := q.RawBytes()
			raw = r[:]
		} else {
			var q curve.G2Affine
			if _, err := q.SetBytes(b[at : at+a.size]); err != nil {
				t.Fatal(err)
			}
			r := q.RawBytes()
			raw = r[:]
		}
		spliced := slices.Concat(b[:at], raw, b[at+a.size:])[:len(b)]
		cases = append(cases, struct {
			name, refusal string
			b             []byte
		}{"written uncompressed", "short buffer", spliced})

		for _, c := range cases {
			t.Run(a.name+" "+c.name, func(t *testing.T) {
				if _, err := sequentially(c.b, n); err == nil {
					t.Fatal("gnark's decoder reads it")
				}
				got, err := readBytes(t, c.b, n)
				var r refusedErr
				if got != nil || !errors.As(err, &r) || !strings.Contains(err.Error(), c.refusal) {
					t.Fatalf("not refused for %q: %v", c.refusal, err)
				}
			})
		}
	}
}

func TestAPhase1OfAnotherLengthIsRefused(t *testing.T) {
	const n = 64
	chunksOf(t, 5)
	b := phase1Bytes(t, n)
	for _, c := range [][]byte{b[:len(b)-1], append(bytes.Clone(b), 0)} {
		var r refusedErr
		if _, err := readBytes(t, c, n); !errors.As(err, &r) || !strings.Contains(err.Error(), "bytes, not") {
			t.Fatal(err)
		}
	}
	for _, a := range arrays(t, n) {
		for _, cut := range []int{a.at, a.at + a.count*a.size - 1} {
			var c mpcsetup.SrsCommons
			_, err := c.ReadFrom(bytes.NewReader(b[3*proofSize : cut]))
			if !errors.Is(err, io.EOF) && !errors.Is(err, io.ErrUnexpectedEOF) {
				t.Fatalf("%s cut at %d: %v", a.name, cut, err)
			}
		}
	}
}
