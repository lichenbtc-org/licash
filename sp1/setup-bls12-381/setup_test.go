package main

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"

	"github.com/consensys/gnark-crypto/ecc"
	curve "github.com/consensys/gnark-crypto/ecc/bls12-381"
	"github.com/consensys/gnark/backend/groth16"
	groth16bls12381 "github.com/consensys/gnark/backend/groth16/bls12-381"
	"github.com/consensys/gnark/backend/groth16/bls12-381/mpcsetup"
	cs "github.com/consensys/gnark/constraint/bls12-381"
	"github.com/consensys/gnark/frontend"
	"github.com/consensys/gnark/frontend/cs/r1cs"
)

// A toy circuit: y = x^5 + x, in a few constraints.
type toy struct {
	X frontend.Variable
	Y frontend.Variable `gnark:",public"`
}

func (c *toy) Define(api frontend.API) error {
	x2 := api.Mul(c.X, c.X)
	x4 := api.Mul(x2, x2)
	x5 := api.Mul(x4, c.X)
	api.AssertIsEqual(c.Y, api.Add(x5, c.X))
	return nil
}

// A setup of the toy circuit, made once: the circuit's file, its domain,
// and the holder's directory.
var made struct {
	once    sync.Once
	circuit string
	n       int
	holder  string
	r       *cs.R1CS
}

func toySetup(t *testing.T) (string, int, string, *cs.R1CS) {
	made.once.Do(func() {
		ccs, err := frontend.Compile(ecc.BLS12_381.ScalarField(), r1cs.NewBuilder, &toy{})
		if err != nil {
			t.Fatal(err)
		}
		r := ccs.(*cs.R1CS)
		dir, err := os.MkdirTemp("", "licash-setup-bls12-381")
		if err != nil {
			t.Fatal(err)
		}
		made.circuit = filepath.Join(dir, "circuit.bin")
		if err := write(made.circuit, r); err != nil {
			t.Fatal(err)
		}
		made.n = int(ecc.NextPowerOfTwo(uint64(r.GetNbConstraints())))
		made.holder = filepath.Join(dir, "holder")
		if err := makeSetup(made.circuit, "", made.n, made.holder); err != nil {
			t.Fatal(err)
		}
		made.r = r
	})
	if made.r == nil {
		t.Fatal("no toy setup")
	}
	return made.circuit, made.n, made.holder, made.r
}

// The hub derives the holder's verifying key, and its proving key proves.
func TestTheHubDerivesHerKeyAndItProves(t *testing.T) {
	circuit, n, holder, r := toySetup(t)
	hub := t.TempDir()
	if err := verifySetup(circuit, "", n, holder, hub); err != nil {
		t.Fatal(err)
	}
	hers, _ := os.ReadFile(filepath.Join(holder, "groth16_vk.bin"))
	its, _ := os.ReadFile(filepath.Join(hub, "groth16_vk.bin"))
	if len(hers) == 0 || !bytes.Equal(hers, its) {
		t.Fatal("the hub derived another verifying key")
	}
	pk := groth16.NewProvingKey(ecc.BLS12_381)
	f, err := os.Open(filepath.Join(hub, "groth16_pk.bin"))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	if err := pk.ReadDump(bufio.NewReader(f)); err != nil {
		t.Fatal(err)
	}
	vk := groth16.NewVerifyingKey(ecc.BLS12_381)
	if _, err := vk.ReadFrom(bytes.NewReader(its)); err != nil {
		t.Fatal(err)
	}
	w, err := frontend.NewWitness(&toy{X: 3, Y: 246}, ecc.BLS12_381.ScalarField())
	if err != nil {
		t.Fatal(err)
	}
	proof, err := groth16.Prove(r, pk, w)
	if err != nil {
		t.Fatal(err)
	}
	public, _ := w.Public()
	if err := groth16.Verify(proof, vk, public); err != nil {
		t.Fatal(err)
	}
}

// The sizes the transcript is checked against are those gnark writes.
func TestTheTranscriptIsOfTheSizesExpected(t *testing.T) {
	_, n, holder, r := toySetup(t)
	for name, want := range map[string]int64{
		"phase1.bin": phase1Size(int64(n)),
		"phase2.bin": phase2Size(pkkLen(r), int64(n-1)),
	} {
		st, err := os.Stat(filepath.Join(holder, name))
		if err != nil {
			t.Fatal(err)
		}
		if st.Size() != want {
			t.Fatalf("%s: %d bytes, expected %d", name, st.Size(), want)
		}
	}
}

// A transcript changed in any of these ways is refused.
func TestATamperedTranscriptIsRefused(t *testing.T) {
	circuit, n, holder, r := toySetup(t)
	n64 := int64(n)
	// Phase 1's offsets: its proofs, N, [β]₂, [τⁱ]₁ from i = 1, [τⁱ]₂.
	const tauProof, n1, beta2, tau1 = 0, 3 * proofSize, 3*proofSize + 8, 3*proofSize + 8 + g2Size
	tau2 := tau1 + (2*n64-2)*g1Size
	// Phase 2's: [δ]₁, PKK's count and points, Z's.
	const pkk = 2 + g1Size + sliceCount
	z := pkk + pkkLen(r)*g1Size + sliceCount
	var infinity curve.G1Affine
	zero := infinity.Bytes()
	strayG1, strayG2 := outsideG1(t), outsideG2(t)
	out1, out2 := strayG1.Bytes(), strayG2.Bytes()
	put := func(at int64, p []byte) func([]byte) []byte {
		return func(b []byte) []byte {
			copy(b[at:], p)
			return b
		}
	}
	copyAt := func(to, from int64, size int) func([]byte) []byte {
		return func(b []byte) []byte {
			copy(b[to:to+int64(size)], b[from:from+int64(size)])
			return b
		}
	}
	for _, c := range []struct {
		name, file, refusal string
		change              func([]byte) []byte
	}{
		{"a [τ²]₁ of another power", "phase1.bin", "phase 1", copyAt(tau1+g1Size, tau1+2*g1Size, g1Size)},
		{"a [τ²]₂ of another power", "phase1.bin", "phase 1", copyAt(tau2+g2Size, tau2+2*g2Size, g2Size)},
		{"a [β]₂ not [β]₁'s", "phase1.bin", "phase 1", copyAt(beta2, tau2, g2Size)},
		{"a contribution of zero", "phase1.bin", "phase 1", func(b []byte) []byte {
			copy(b[tauProof:], zero[:])
			return b
		}},
		{"a [τ²]₁ off the group", "phase1.bin", "subgroup", put(tau1+g1Size, out1[:])},
		{"a [τ²]₂ off the group", "phase1.bin", "subgroup", put(tau2+g2Size, out2[:])},
		{"a [β]₂ off the group", "phase1.bin", "subgroup", put(beta2, out2[:])},
		{"a proof off the group", "phase1.bin", "subgroup", put(tauProof, out1[:])},
		{"a [δ]₁ off the group", "phase2.bin", "subgroup", put(2, out1[:])},
		{"a PKK point off the group", "phase2.bin", "point decompression failed", put(pkk, out1[:])},
		{"a Z point off the group", "phase2.bin", "point decompression failed", put(z, out1[:])},
		{"another domain", "phase1.bin", "of domain", func(b []byte) []byte {
			b[n1+7] ^= 1
			return b
		}},
		{"a byte more", "phase1.bin", "bytes, not", func(b []byte) []byte { return append(b, 0) }},
		{"a byte less", "phase2.bin", "bytes, not", func(b []byte) []byte { return b[:len(b)-1] }},
		{"a PKK point of another", "phase2.bin", "phase 2", copyAt(pkk, pkk+g1Size, g1Size)},
		{"a Z point of another", "phase2.bin", "phase 2", copyAt(z, z+g1Size, g1Size)},
		{"a commitment", "phase2.bin", "commitments", func(b []byte) []byte {
			b[1] = 1
			return b
		}},
		{"PKK's count", "phase2.bin", "PKK points", func(b []byte) []byte {
			b[pkk-1] ^= 1
			return b
		}},
	} {
		t.Run(c.name, func(t *testing.T) {
			in := t.TempDir()
			for _, f := range []string{"phase1.bin", "phase2.bin"} {
				b, err := os.ReadFile(filepath.Join(holder, f))
				if err != nil {
					t.Fatal(err)
				}
				if f == c.file {
					b = c.change(b)
				}
				if err := os.WriteFile(filepath.Join(in, f), b, 0o644); err != nil {
					t.Fatal(err)
				}
			}
			err := verifySetup(circuit, "", n, in, t.TempDir())
			t.Log(err)
			if err == nil || !strings.Contains(err.Error(), c.refusal) {
				t.Fatalf("not refused for %q: %v", c.refusal, err)
			}
			// The transcript's fault, which the hub refuses it for.
			var r refusedErr
			if !errors.As(err, &r) {
				t.Fatalf("not the transcript's fault: %v", err)
			}
		})
	}
}

// Another circuit than SP1's is refused by its digest.
func TestAnotherCircuitIsRefused(t *testing.T) {
	circuit, _, _, _ := toySetup(t)
	_, err := readCircuit(circuit, circuitSHA256)
	if err == nil || !strings.Contains(err.Error(), "not SP1's circuit") {
		t.Fatalf("not refused: %v", err)
	}
	// The hub's fault, not her transcript's.
	var r refusedErr
	if errors.As(err, &r) {
		t.Fatalf("taken for the transcript's fault: %v", err)
	}
}

// A point of the curve, not of its subgroup of order r: BLS12-381's
// cofactors are not one, so a transcript's points must be checked.
func outsideG1(t *testing.T) curve.G1Affine {
	var p curve.G1Affine
	for x := uint64(1); x < 100; x++ {
		p.X.SetUint64(x)
		y2 := p.X
		y2.Square(&p.X).Mul(&y2, &p.X)
		b := p.X
		b.SetUint64(4)
		y2.Add(&y2, &b)
		if p.Y.Sqrt(&y2) != nil && p.IsOnCurve() && !p.IsInSubGroup() {
			return p
		}
	}
	t.Fatal("no point of G1's curve outside its subgroup")
	return p
}

func outsideG2(t *testing.T) curve.G2Affine {
	var p curve.G2Affine
	for x := uint64(1); x < 100; x++ {
		p.X.A0.SetUint64(x)
		y2 := p.X
		y2.Square(&p.X).Mul(&y2, &p.X)
		b := p.X
		b.A0.SetUint64(4)
		b.A1.SetUint64(4)
		y2.Add(&y2, &b)
		if y2.Legendre() != 1 {
			continue
		}
		p.Y.Sqrt(&y2)
		if p.IsOnCurve() && !p.IsInSubGroup() {
			return p
		}
	}
	t.Fatal("no point of G2's curve outside its subgroup")
	return p
}

// A circuit of the wrap circuit's count of public inputs.
type fivePublic struct {
	X frontend.Variable
	Y [5]frontend.Variable `gnark:",public"`
}

func (c *fivePublic) Define(api frontend.API) error {
	p := c.X
	for _, y := range c.Y {
		p = api.Mul(p, c.X)
		api.AssertIsEqual(y, p)
	}
	return nil
}

func compile(t *testing.T, c frontend.Circuit) *cs.R1CS {
	ccs, err := frontend.Compile(ecc.BLS12_381.ScalarField(), r1cs.NewBuilder, c)
	if err != nil {
		t.Fatal(err)
	}
	return ccs.(*cs.R1CS)
}

// The verifying key of a circuit of the wrap circuit's public inputs is
// laid out as SP1's (testdata/groth16_vk.bin, the development key of the
// pinned circuit): 732 bytes, K of the one wire and five inputs at byte
// 432, and no commitment.
func TestTheVerifyingKeyIsLaidOutAsSP1s(t *testing.T) {
	dir := t.TempDir()
	r := compile(t, &fivePublic{})
	circuit := filepath.Join(dir, "circuit.bin")
	if err := write(circuit, r); err != nil {
		t.Fatal(err)
	}
	n := int(ecc.NextPowerOfTwo(uint64(r.GetNbConstraints())))
	holder, hub := filepath.Join(dir, "holder"), filepath.Join(dir, "hub")
	if err := makeSetup(circuit, "", n, holder); err != nil {
		t.Fatal(err)
	}
	if err := verifySetup(circuit, "", n, holder, hub); err != nil {
		t.Fatal(err)
	}
	ours, err := os.ReadFile(filepath.Join(hub, "groth16_vk.bin"))
	if err != nil {
		t.Fatal(err)
	}
	sp1s, err := os.ReadFile(filepath.Join("testdata", "groth16_vk.bin"))
	if err != nil {
		t.Fatal(err)
	}
	if len(ours) != 732 || len(sp1s) != len(ours) {
		t.Fatalf("%d bytes, SP1's %d", len(ours), len(sp1s))
	}
	// K's count, then the committed wires' and the commitment keys' counts.
	const kCount, tail = 3*g1Size + 3*g2Size, 8
	for _, b := range [][]byte{ours, sp1s} {
		if got := binary.BigEndian.Uint32(b[kCount:]); got != 6 {
			t.Fatalf("K of %d points", got)
		}
		if !bytes.Equal(b[len(b)-tail:], make([]byte, tail)) {
			t.Fatalf("commitments: %x", b[len(b)-tail:])
		}
		var vk groth16bls12381.VerifyingKey
		read, err := vk.ReadFrom(bytes.NewReader(b))
		if err != nil || read != int64(len(b)) || len(vk.G1.K) != 6 {
			t.Fatalf("read %d bytes, K of %d: %v", read, len(vk.G1.K), err)
		}
	}
}

// A circuit of 4200 constraints: its domain past the size from which the
// patched Lagrange basis is spread over the cores, and its X of more terms
// than the patched Phase 2 sums one by one.
type long struct {
	X frontend.Variable
	Y frontend.Variable `gnark:",public"`
}

func (c *long) Define(api frontend.API) error {
	p := c.X
	for range 4199 {
		p = api.Mul(p, c.X)
	}
	api.AssertIsEqual(c.Y, p)
	return nil
}

// gnark.patch changes no byte: the keys of a setup of no contribution,
// which is its beacons' alone and so the same at each run, have the digests
// unpatched gnark v0.16.5 gives.
func TestThePatchedCeremonyWritesWhatGnarkDoes(t *testing.T) {
	r := compile(t, &long{})
	n := ecc.NextPowerOfTwo(uint64(r.GetNbConstraints()))
	commons, err := mpcsetup.VerifyPhase1(n, []byte("phase 1"))
	if err != nil {
		t.Fatal(err)
	}
	pk, vk, err := mpcsetup.VerifyPhase2(r, &commons, []byte("phase 2"))
	if err != nil {
		t.Fatal(err)
	}
	for _, k := range []struct {
		name, want string
		key        io.WriterTo
	}{
		{"proving", "21f85e5c7b57cb9f102dd906c16c3946a83547de1bc93620831548127254e5dc", pk},
		{"verifying", "b23f9d039b3f9c8dcb998ac9dc5cbe4f8c36d4e5f6d3488bcab8ddcf734ce6b7", vk},
	} {
		h := sha256.New()
		if _, err := k.key.WriteTo(h); err != nil {
			t.Fatal(err)
		}
		if got := hex.EncodeToString(h.Sum(nil)); got != k.want {
			t.Errorf("the %s key: SHA-256 %s, not gnark's %s", k.name, got, k.want)
		}
	}
}
