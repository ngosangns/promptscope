package updater

// The rules of formal/update/Update.tla, checked on the real Run: random
// installs, releases, --force, a second run finishing while the first is still
// asking GitHub, and death after any rename.

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"io"
	"math/rand"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"golang.org/x/mod/semver"
)

type release struct {
	version string
	// during runs while FetchLatest is answering, like another process.
	during func()
}

func payloadOf(rawURL, version string) []byte {
	if strings.Contains(rawURL, "promptscope-update-") {
		return []byte("updater!")
	}
	return []byte("promptscope " + version)
}

func (r release) FetchLatest(context.Context) (string, error) {
	payload := payloadOf("", r.version)
	sum := sha256.Sum256(payload)
	body := releaseJSON("v"+r.version, "promptscope-v"+r.version+"-darwin-arm64", uint64(len(payload)), "sha256:"+hex.EncodeToString(sum[:]), false, false)
	if r.during != nil {
		r.during()
	}
	return body, nil
}

func (r release) Download(_ context.Context, rawURL, dest string) error {
	return os.WriteFile(dest, payloadOf(rawURL, r.version), 0o644)
}

type died struct{}

type install struct {
	t    *testing.T
	home string
}

func newInstall(t *testing.T, version string) install {
	in := install{t: t, home: t.TempDir()}
	l := layoutFromHome(in.home)
	for _, dir := range []string{l.dir, filepath.Dir(l.link)} {
		if err := os.MkdirAll(dir, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(l.versioned(version), payloadOf("", version), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(l.versioned(version), l.link); err != nil {
		t.Fatal(err)
	}
	return in
}

// installed fails the test unless the command on PATH is a complete binary.
func (in install) installed(when string) string {
	link := layoutFromHome(in.home).link
	data, err := os.ReadFile(link)
	if err != nil {
		in.t.Fatalf("%s: the installed command does not run: %v", when, err)
	}
	version, ok := strings.CutPrefix(string(data), "promptscope ")
	if !ok {
		in.t.Fatalf("%s: the installed command is %q", when, data)
	}
	return version
}

// run is one `promptscope update` started by the installed command.
func (in install) run(started string, r release, args ...string) {
	_ = Run(context.Background(), Options{
		Args:              args,
		Version:           started,
		Home:              in.home,
		CurrentExe:        layoutFromHome(in.home).versioned(started),
		PlatformSupported: boolPtr(true),
		Transport:         r,
		Smoke:             func(string) (string, error) { return r.version, nil },
		Stdout:            io.Discard,
		Stderr:            io.Discard,
	})
}

func TestInstallSurvivesDeathAfterAnyRename(t *testing.T) {
	defer func(real func(string, string) error) { renameFile = real }(renameFile)
	for _, latest := range []string{"1.1.0", "1.0.0"} {
		for stop := 1; ; stop++ {
			in := newInstall(t, "1.0.0")
			calls := 0
			renameFile = func(from, to string) error {
				err := os.Rename(from, to)
				if calls++; calls == stop {
					panic(died{})
				}
				return err
			}
			dead := func() (dead bool) {
				defer func() {
					if p := recover(); p != nil {
						if _, ok := p.(died); !ok {
							panic(p)
						}
						dead = true
					}
				}()
				in.run("1.0.0", release{version: latest}, "--force")
				return false
			}()
			in.installed("release " + latest + " killed")
			if !dead {
				break
			}
		}
	}
}

func TestOverlappingRunsNeverDowngrade(t *testing.T) {
	versions := []string{"1.0.0", "1.1.0", "1.2.0", "1.3.0"}
	random := rand.New(rand.NewSource(1))
	for round := 0; round < 60; round++ {
		in := newInstall(t, versions[0])
		published := 0
		for step := 0; step < 6; step++ {
			before := in.installed("step")
			if published < len(versions)-1 {
				published += random.Intn(2)
			}
			first := release{version: versions[published]}
			peak := before
			if random.Intn(2) == 0 {
				// A newer release appears and a second run installs it while
				// the first still holds its older answer.
				published = min(published+1, len(versions)-1)
				other := release{version: versions[published]}
				first.during = func() {
					in.run(before, other)
					peak = in.installed("second run")
				}
			}
			var args []string
			if random.Intn(3) == 0 {
				args = []string{"--force"}
			}
			in.run(before, first, args...)
			after := in.installed("after a run")
			if semver.Compare("v"+after, "v"+peak) < 0 {
				t.Fatalf("round %d step %d: went back from %s to %s", round, step, peak, after)
			}
		}
	}
}
