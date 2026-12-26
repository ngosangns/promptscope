package updater

import (
	"crypto/sha256"
	"encoding/hex"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// install.sh on a release read from a folder, into a temporary HOME: every
// file is checked before any is installed, and uninstall leaves a foreign link.
func TestInstallScriptInstallsAllOrNothing(t *testing.T) {
	script, err := filepath.Abs("../../../install.sh")
	if err != nil {
		t.Fatal(err)
	}
	write := func(path, text string) {
		t.Helper()
		if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte(text), 0o755); err != nil {
			t.Fatal(err)
		}
	}
	// The script refuses other machines; this is the machine it is for.
	tools := t.TempDir()
	write(filepath.Join(tools, "uname"), "#!/bin/sh\n[ \"$1\" = -s ] && echo Darwin || echo arm64\n")

	assets := []string{"promptscope-v1.2.0-darwin-arm64", "promptscope-update-v1.2.0-darwin-arm64"}
	// Each case breaks one of the two files, or one of their checksum lines.
	for broken := -1; broken < 4; broken++ {
		release, home := t.TempDir(), t.TempDir()
		sums := ""
		for at, name := range assets {
			write(filepath.Join(release, name), "content of "+name)
			sum := sha256.Sum256([]byte("content of " + name))
			if broken != 2+at {
				sums += hex.EncodeToString(sum[:]) + "  " + name + "\n"
			}
			if broken == at {
				write(filepath.Join(release, name), "something else")
			}
		}
		write(filepath.Join(release, "SHA256SUMS"), sums)
		run := func(args ...string) (string, error) {
			command := exec.Command("bash", append([]string{script}, args...)...)
			command.Env = []string{
				"HOME=" + home, "PATH=" + tools + ":/usr/bin:/bin", "TMPDIR=" + t.TempDir(),
				"NS_INSTALL_TAG=v1.2.0", "NS_INSTALL_BASE_URL=file://" + release,
			}
			out, err := command.CombinedOutput()
			return string(out), err
		}
		out, err := run("--cli-only")
		link := filepath.Join(home, ".local/bin/promptscope")
		bin := filepath.Join(home, ".local/share/promptscope/bin")
		if broken >= 0 {
			if err == nil {
				t.Fatalf("case %d installed: %s", broken, out)
			}
			if _, err := os.Lstat(link); err == nil {
				t.Fatalf("case %d left a command: %s", broken, out)
			}
			if entries, _ := os.ReadDir(bin); len(entries) != 0 {
				t.Fatalf("case %d left %d files: %s", broken, len(entries), out)
			}
			continue
		}
		if err != nil {
			t.Fatalf("install: %v\n%s", err, out)
		}
		if got, err := os.ReadFile(link); err != nil || string(got) != "content of "+assets[0] {
			t.Fatalf("installed %q, %v", got, err)
		}
		if got, err := os.ReadFile(filepath.Join(bin, "promptscope-update-1.2.0")); err != nil || !strings.HasSuffix(string(got), assets[1]) {
			t.Fatalf("companion %q, %v", got, err)
		}
		if err := os.Remove(link); err != nil {
			t.Fatal(err)
		}
		if err := os.Symlink("/elsewhere/promptscope", link); err != nil {
			t.Fatal(err)
		}
		if out, err := run("--uninstall"); err != nil {
			t.Fatalf("uninstall: %v\n%s", err, out)
		}
		if target, err := os.Readlink(link); err != nil || target != "/elsewhere/promptscope" {
			t.Fatalf("a link to another install was touched: %q %v", target, err)
		}
		if _, err := os.Stat(bin); !os.IsNotExist(err) {
			t.Fatalf("uninstall left %s: %v", bin, err)
		}
	}
}
