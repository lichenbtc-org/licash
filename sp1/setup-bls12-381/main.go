// licash-setup-bls12-381 makes a Groth16 setup of SP1's wrap circuit on
// BLS12-381 of one's own, and checks one made by another: licash-setup
// (sp1/setup, docs/sp1.md, "A setup of her own") on the curve of SP1's
// BLS12-381 wrapper (succinctlabs/sp1#3086, unreleased).
//
//	licash-setup-bls12-381 make <groth16_circuit.bin> <out>
//	licash-setup-bls12-381 verify <groth16_circuit.bin> <transcript> <out>
//
// `make` is the holder's: one contribution to each phase of gnark's MPC
// setup (the gnark SP1's FFI links), each sealed with a constant beacon. It
// writes the transcript (phase1.bin, phase2.bin) and the verifying key
// (groth16_vk.bin), and keeps no secret: whoever knew the contributions
// could forge proofs under the key, which only she verifies.
//
// `verify` is the hub's: it checks the transcript as gnark's verifier
// does, from its own start and with the pinned circuit, and derives both
// keys itself (groth16_pk.bin as SP1's FFI reads it, groth16_vk.bin). A
// transcript that verifies is an honest setup for some τ, α, β, δ: its keys
// prove every statement the circuit holds. The transcript is checked for
// its exact size and lengths before it is read, since gnark allocates what
// its lengths say, and each of its points for its subgroup as it is read.
package main

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"log"
	"os"
	"path/filepath"
	"runtime"
	"runtime/debug"
	"time"

	curve "github.com/consensys/gnark-crypto/ecc/bls12-381"
	groth16bls12381 "github.com/consensys/gnark/backend/groth16/bls12-381"
	"github.com/consensys/gnark/backend/groth16/bls12-381/mpcsetup"
	"github.com/consensys/gnark/constraint"
	cs "github.com/consensys/gnark/constraint/bls12-381"
)

// The development circuit of SP1's Groth16 wrap on BLS12-381, as the SDK of
// succinctlabs/sp1#3086 at 3549a2730dd752524bb56913891f15b0270cbad9 builds
// it, ahead of a release: the file's SHA-256.
const circuitSHA256 = "7c3661500507d52f560d4394481f73daf9ed575eee5a15dde991ca1d07e9774e"

// Its domain: 2^24, the power of two at or above its constraints.
const domain = 1 << 24

// The beacon each phase is sealed with: a constant, as no contributor
// follows hers (a hub that wants to may contribute after her, a later
// format).
var beacon = []byte("licash/setup/bls12-381/v1")

const (
	g1Size     = curve.SizeOfG1AffineCompressed
	g2Size     = curve.SizeOfG2AffineCompressed
	proofSize  = g1Size + g2Size // an UpdateProof
	hashSize   = sha256.Size
	challenge  = 1 + hashSize // a challenge, as gnark writes it
	sliceCount = 4            // a slice's length, as gnark's encoder writes it
)

// The size of a Phase 1 transcript of one contribution on domain n: its
// three proofs, n, [β]₂, [τⁱ]₁ (i in 1..2n-2), [τⁱ]₂ (i in 1..n-1), [βτⁱ]₁
// and [ατⁱ]₁ (i in 0..n-1), its challenge.
func phase1Size(n int64) int64 {
	return 3*proofSize + 8 + g2Size + (2*n-2)*g1Size + (n-1)*g2Size + 2*n*g1Size + challenge
}

// The size of a Phase 2 transcript of one contribution, of a circuit with
// no commitments, its PKK pkk points and its Z z: the count of
// commitments, [δ]₁, PKK, Z, [δ]₂, its proof, its challenge.
func phase2Size(pkk, z int64) int64 {
	return 2 + g1Size + sliceCount + pkk*g1Size + sliceCount + z*g1Size + g2Size + proofSize + challenge
}

func main() {
	log.SetFlags(log.Ltime)
	args := os.Args[1:]
	var err error
	switch {
	case len(args) == 3 && args[0] == "make":
		err = makeSetup(args[1], circuitSHA256, domain, args[2])
	case len(args) == 4 && args[0] == "verify":
		err = verifySetup(args[1], circuitSHA256, domain, args[2], args[3])
	default:
		err = errors.New("usage: licash-setup-bls12-381 make <groth16_circuit.bin> <out> | verify <groth16_circuit.bin> <transcript> <out>")
	}
	if err != nil {
		var r refusedErr
		if errors.As(err, &r) {
			log.Print(err)
			os.Exit(exitRefused)
		}
		log.Fatal(err)
	}
}

// exitRefused is the exit code of verify for a transcript it refuses; any
// other failure (of the machine checking it: a file it can't read or
// write, the circuit, memory) exits 1, or 2 as Go's runtime crashes.
const exitRefused = 3

// refusedErr is a fault of the transcript itself.
type refusedErr struct{ error }

func (e refusedErr) Unwrap() error { return e.error }

func refuse(err error) error {
	if err == nil {
		return nil
	}
	return refusedErr{err}
}

func step(what string, start time.Time) {
	var m runtime.MemStats
	runtime.ReadMemStats(&m)
	log.Printf("%s: %s (%.1f GB in use)", what, time.Since(start).Round(time.Second), float64(m.Sys)/1e9)
}

// readCircuit reads the circuit at path, refused unless its SHA-256 is
// want (none if want is empty: tests).
func readCircuit(path, want string) (*cs.R1CS, error) {
	start := time.Now()
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	if want != "" {
		h := sha256.New()
		if _, err := io.Copy(h, bufio.NewReaderSize(f, 1<<20)); err != nil {
			return nil, err
		}
		if got := hex.EncodeToString(h.Sum(nil)); got != want {
			return nil, fmt.Errorf("%s: SHA-256 %s, not SP1's circuit %s", path, got, want)
		}
		if _, err := f.Seek(0, io.SeekStart); err != nil {
			return nil, err
		}
	}
	r := new(cs.R1CS)
	if _, err := r.ReadFrom(bufio.NewReaderSize(f, 1<<20)); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	step(fmt.Sprintf("read the circuit (%d constraints)", r.GetNbConstraints()), start)
	return r, nil
}

// pkkLen is the length of the circuit's PKK: its private wires, as
// Phase 2 counts them for a circuit with no commitments.
func pkkLen(r *cs.R1CS) int64 {
	return int64(r.GetNbInternalVariables() + r.GetNbSecretVariables())
}

func noCommitments(r *cs.R1CS) error {
	if n := len(r.CommitmentInfo.(constraint.Groth16Commitments)); n != 0 {
		return fmt.Errorf("a circuit of %d commitments: SP1's has none", n)
	}
	return nil
}

// makeSetup makes a setup of the circuit at circuit (refused unless its
// SHA-256 is want) on domain n, into out. The circuit is read once Phase 1
// is sealed: the two do not fit in memory at once.
func makeSetup(circuit, want string, n int, out string) error {
	if err := os.MkdirAll(out, 0o755); err != nil {
		return err
	}
	start := time.Now()
	p1 := mpcsetup.NewPhase1(uint64(n))
	p1.Contribute()
	step("phase 1: contributed", start)
	if err := write(filepath.Join(out, "phase1.bin"), p1); err != nil {
		return err
	}
	start = time.Now()
	commons := p1.Seal(beacon)
	p1 = nil
	release()
	step("phase 1: sealed", start)

	r, err := readCircuit(circuit, want)
	if err != nil {
		return err
	}
	if err := fits(r, n); err != nil {
		return err
	}
	start = time.Now()
	var p2 mpcsetup.Phase2
	evals := p2.Initialize(r, &commons)
	step("phase 2: initialized", start)
	start = time.Now()
	p2.Contribute()
	step("phase 2: contributed", start)
	if err := write(filepath.Join(out, "phase2.bin"), &p2); err != nil {
		return err
	}
	start = time.Now()
	_, vk := p2.Seal(&commons, &evals, beacon)
	step("phase 2: sealed", start)
	return write(filepath.Join(out, "groth16_vk.bin"), vk)
}

func fits(r *cs.R1CS, n int) error {
	if err := noCommitments(r); err != nil {
		return err
	}
	if c := r.GetNbConstraints(); c > n || 2*c <= n {
		return fmt.Errorf("a circuit of %d constraints, not of domain %d", c, n)
	}
	return nil
}

func verifySetup(circuit, want string, n int, in, out string) error {
	// Phase 1 first, before the circuit is read: the two do not fit in
	// memory at once.
	p1, err := readPhase1(filepath.Join(in, "phase1.bin"), n)
	if err != nil {
		return err
	}
	start := time.Now()
	commons, err := mpcsetup.VerifyPhase1(uint64(n), beacon, p1)
	if err != nil {
		return refuse(fmt.Errorf("phase 1: %w", err))
	}
	p1 = nil
	release()
	step("phase 1: verified", start)
	if err := checkCommons(&commons, n); err != nil {
		return refuse(err)
	}

	r, err := readCircuit(circuit, want)
	if err != nil {
		return err
	}
	if err := fits(r, n); err != nil {
		return err
	}
	p2, err := readPhase2(filepath.Join(in, "phase2.bin"), pkkLen(r), int64(n-1))
	if err != nil {
		return err
	}
	start = time.Now()
	pk, vk, err := mpcsetup.VerifyPhase2(r, &commons, beacon, p2)
	if err != nil {
		return refuse(fmt.Errorf("phase 2: %w", err))
	}
	step("phase 2: verified", start)
	if err := checkKeys(pk.(*groth16bls12381.ProvingKey), vk.(*groth16bls12381.VerifyingKey)); err != nil {
		return refuse(err)
	}
	if err := os.MkdirAll(out, 0o755); err != nil {
		return err
	}
	if err := writeWith(filepath.Join(out, "groth16_pk.bin"), pk.(*groth16bls12381.ProvingKey).WriteDump); err != nil {
		return err
	}
	return write(filepath.Join(out, "groth16_vk.bin"), vk)
}

// readPhase1 reads a Phase 1 transcript of one contribution on domain n,
// refused unless of its exact size and of n.
func readPhase1(path string, n int) (*mpcsetup.Phase1, error) {
	f, err := sized(path, phase1Size(int64(n)))
	if err != nil {
		return nil, err
	}
	defer f.Close()
	head := make([]byte, 3*proofSize+8)
	if _, err := f.ReadAt(head, 0); err != nil {
		return nil, err
	}
	if got := binary.BigEndian.Uint64(head[3*proofSize:]); got != uint64(n) {
		return nil, refuse(fmt.Errorf("%s: of domain %d, not %d", path, got, n))
	}
	start := time.Now()
	p := new(mpcsetup.Phase1)
	if err := readAll(f, p); err != nil {
		return nil, refuse(fmt.Errorf("%s: %w", path, err))
	}
	step("phase 1: read", start)
	return p, nil
}

// readPhase2 reads a Phase 2 transcript of one contribution, of no
// commitments, its PKK pkk points and its Z z, refused unless of its
// exact size and of those.
func readPhase2(path string, pkk, z int64) (*mpcsetup.Phase2, error) {
	f, err := sized(path, phase2Size(pkk, z))
	if err != nil {
		return nil, err
	}
	defer f.Close()
	at := func(off int64, size int) (uint64, error) {
		b := make([]byte, 8)
		if _, err := f.ReadAt(b[8-size:], off); err != nil {
			return 0, err
		}
		return binary.BigEndian.Uint64(b), nil
	}
	for _, field := range []struct {
		what string
		off  int64
		size int
		want uint64
	}{
		{"commitments", 0, 2, 0},
		{"PKK points", 2 + g1Size, sliceCount, uint64(pkk)},
		{"Z points", 2 + g1Size + sliceCount + pkk*g1Size, sliceCount, uint64(z)},
	} {
		got, err := at(field.off, field.size)
		if err != nil {
			return nil, err
		}
		if got != field.want {
			return nil, refuse(fmt.Errorf("%s: %d %s, not %d", path, got, field.what, field.want))
		}
	}
	start := time.Now()
	p := new(mpcsetup.Phase2)
	if err := readAll(f, p); err != nil {
		return nil, refuse(fmt.Errorf("%s: %w", path, err))
	}
	step("phase 2: read", start)
	return p, nil
}

func sized(path string, want int64) (*os.File, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	st, err := f.Stat()
	if err == nil && st.Size() != want {
		err = refuse(fmt.Errorf("%s: %d bytes, not the %d of a transcript of one contribution", path, st.Size(), want))
	}
	if err != nil {
		f.Close()
		return nil, err
	}
	return f, nil
}

// readAll reads r whole from f, which it must end.
func readAll(f *os.File, r io.ReaderFrom) error {
	if _, err := f.Seek(0, io.SeekStart); err != nil {
		return err
	}
	b := bufio.NewReaderSize(f, 1<<20)
	if _, err := r.ReadFrom(b); err != nil {
		return err
	}
	if _, err := b.ReadByte(); err != io.EOF {
		return errors.New("bytes past the transcript")
	}
	return nil
}

// checkCommons asserts of the sealed Phase 1 what its verification
// implies (a defense against a slip in it): τ, α and β are not zero, β the
// same in both groups, and τ no n-th root of unity (a key unsound for its
// verifier, if one of no use to her).
func checkCommons(c *mpcsetup.SrsCommons, n int) error {
	_, _, g1, g2 := curve.Generators()
	if !c.G1.Tau[0].Equal(&g1) || !c.G2.Tau[0].Equal(&g2) {
		return errors.New("phase 1: τ⁰ is not the generator")
	}
	for _, p := range []*curve.G1Affine{&c.G1.Tau[1], &c.G1.AlphaTau[0], &c.G1.BetaTau[0]} {
		if p.IsInfinity() {
			return errors.New("phase 1: τ, α or β is zero")
		}
	}
	if c.G2.Tau[1].IsInfinity() || c.G2.Beta.IsInfinity() {
		return errors.New("phase 1: τ or β is zero")
	}
	if ok, err := curve.PairingCheck(
		[]curve.G1Affine{c.G1.BetaTau[0], negG1(g1)},
		[]curve.G2Affine{g2, c.G2.Beta},
	); err != nil || !ok {
		return errors.New("phase 1: β is not the same in both groups")
	}
	if c.G1.Tau[n].Equal(&c.G1.Tau[0]) {
		return errors.New("phase 1: τ is a root of unity of the domain")
	}
	return nil
}

// checkKeys asserts of the derived keys what Phase 2's verification
// implies: δ not zero and the same in both groups, and no commitments.
func checkKeys(pk *groth16bls12381.ProvingKey, vk *groth16bls12381.VerifyingKey) error {
	_, _, g1, g2 := curve.Generators()
	if vk.G1.Delta.IsInfinity() || vk.G2.Delta.IsInfinity() {
		return errors.New("phase 2: δ is zero")
	}
	if ok, err := curve.PairingCheck(
		[]curve.G1Affine{vk.G1.Delta, negG1(g1)},
		[]curve.G2Affine{g2, vk.G2.Delta},
	); err != nil || !ok {
		return errors.New("phase 2: δ is not the same in both groups")
	}
	if !pk.G1.Delta.Equal(&vk.G1.Delta) {
		return errors.New("phase 2: the keys' δ differ")
	}
	if len(vk.PublicAndCommitmentCommitted) != 0 || len(pk.CommitmentKeys) != 0 {
		return errors.New("phase 2: keys with commitments")
	}
	return nil
}

func negG1(p curve.G1Affine) curve.G1Affine {
	var q curve.G1Affine
	q.Neg(&p)
	return q
}

func release() {
	runtime.GC()
	debug.FreeOSMemory()
}

func write(path string, w io.WriterTo) error {
	return writeWith(path, func(o io.Writer) error {
		_, err := w.WriteTo(o)
		return err
	})
}

// writeWith writes path through a temporary file, synced and renamed: a
// file at path is whole.
func writeWith(path string, w func(io.Writer) error) error {
	start := time.Now()
	tmp := path + ".part"
	f, err := os.Create(tmp)
	if err != nil {
		return err
	}
	b := bufio.NewWriterSize(f, 1<<20)
	if err = w(b); err == nil {
		if err = b.Flush(); err == nil {
			err = f.Sync()
		}
	}
	if cerr := f.Close(); err == nil {
		err = cerr
	}
	if err == nil {
		err = os.Rename(tmp, path)
	}
	if err != nil {
		os.Remove(tmp)
		return err
	}
	step("wrote "+filepath.Base(path), start)
	if filepath.Base(path) == "groth16_vk.bin" {
		var v bytes.Buffer
		if err := w(&v); err == nil {
			sum := sha256.Sum256(v.Bytes())
			log.Printf("groth16_vk.bin: %d bytes, SHA-256 %x", v.Len(), sum)
		}
	}
	return nil
}
