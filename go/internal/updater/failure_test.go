package updater

// The real GitHub client against a fake network, and the install paths that
// must leave the old version in place when something goes wrong.

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

const testToken = "test-token-not-a-secret"

type fakeNet struct {
	seen   []*http.Request
	answer func(*http.Request) (*http.Response, error)
}

func (f *fakeNet) RoundTrip(request *http.Request) (*http.Response, error) {
	f.seen = append(f.seen, request.Clone(context.Background()))
	return f.answer(request)
}

func reply(status int, location, body string) *http.Response {
	header := http.Header{}
	if location != "" {
		header.Set("Location", location)
	}
	return &http.Response{StatusCode: status, Header: header, Body: io.NopCloser(strings.NewReader(body))}
}

func clientOver(net *fakeNet, url string) *GitHubReleaseClient {
	client := newGitHubReleaseClient(url, testToken)
	client.http.Transport = net
	return client
}

func TestTheTokenStaysOnGitHub(t *testing.T) {
	const asset = "https://github.com/ngosangns/promptscope/releases/download/v1.1.0/a"
	net := &fakeNet{answer: func(r *http.Request) (*http.Response, error) {
		if r.URL.Host == "github.com" {
			return reply(302, "https://release-assets.githubusercontent.com/a", ""), nil
		}
		return reply(200, "", "bytes"), nil
	}}
	dest := filepath.Join(t.TempDir(), "a")
	if err := clientOver(net, "").Download(context.Background(), asset, dest); err != nil {
		t.Fatal(err)
	}
	if len(net.seen) != 2 || net.seen[0].Header.Get("Authorization") != "Bearer "+testToken {
		t.Fatalf("requests %v", net.seen)
	}
	if got := net.seen[1].Header.Get("Authorization"); got != "" {
		t.Fatal("the asset CDN received the token")
	}
	for _, url := range []string{
		"https://github.com.evil.example/a",
		"http://github.com/a",
		"https://github.com:8443/a",
		"https://release-assets.githubusercontent.com/a",
	} {
		if bearerFor(url, testToken) != "" {
			t.Errorf("token offered to %s", url)
		}
	}
}

func TestARedirectOffGitHubIsNotFollowed(t *testing.T) {
	for _, target := range []string{"https://evil.example/a", "http://github.com/a", "https://github.com.evil.example/a"} {
		net := &fakeNet{answer: func(*http.Request) (*http.Response, error) { return reply(302, target, ""), nil }}
		dest := filepath.Join(t.TempDir(), "a")
		err := clientOver(net, "").Download(context.Background(), "https://github.com/a", dest)
		if err == nil || !strings.Contains(err.Error(), "refusing redirect") || len(net.seen) != 1 {
			t.Fatalf("%s: err %v after %d requests", target, err, len(net.seen))
		}
		if _, statErr := os.Stat(dest); !os.IsNotExist(statErr) {
			t.Fatal("a refused download left a file")
		}
	}
}

func TestGitHubFailuresAreReported(t *testing.T) {
	cases := []struct {
		name   string
		answer func(*http.Request) (*http.Response, error)
		want   string
	}{
		{"rate limit", func(*http.Request) (*http.Response, error) { return reply(403, "", ""), nil }, "rate limit"},
		{"too many", func(*http.Request) (*http.Response, error) { return reply(429, "", ""), nil }, "rate limit"},
		{"outage", func(*http.Request) (*http.Response, error) { return reply(503, "", ""), nil }, "HTTP 503"},
		{"offline", func(*http.Request) (*http.Response, error) { return nil, errors.New("no route to host") }, "no route to host"},
	}
	for _, c := range cases {
		client := clientOver(&fakeNet{answer: c.answer}, "https://api.github.com/x")
		_, err := client.FetchLatest(context.Background())
		if err == nil || !strings.Contains(fetchMessage(err, "GitHub request failed"), c.want) {
			t.Errorf("%s: %v", c.name, err)
		}
	}

	// A connection that drops half way is an error, not a short binary.
	net := &fakeNet{answer: func(*http.Request) (*http.Response, error) {
		response := reply(200, "", "")
		response.Body = io.NopCloser(io.MultiReader(strings.NewReader("half"), failingReader{}))
		return response, nil
	}}
	err := clientOver(net, "").Download(context.Background(), "https://github.com/a", filepath.Join(t.TempDir(), "a"))
	if err == nil || !strings.Contains(err.Error(), "download failed") {
		t.Fatalf("truncated body: %v", err)
	}
}

type failingReader struct{}

func (failingReader) Read([]byte) (int, error) { return 0, io.ErrUnexpectedEOF }

// installed lays out version 1.0.0 the way `task cli:install` does.
func installed(t *testing.T) (home, current, link string) {
	t.Helper()
	home = t.TempDir()
	current = filepath.Join(home, ".local", "share", "promptscope", "bin", "promptscope-1.0.0")
	link = filepath.Join(home, ".local", "bin", "promptscope")
	for _, dir := range []string{filepath.Dir(current), filepath.Dir(link)} {
		if err := os.MkdirAll(dir, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(current, []byte("old"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink("../share/promptscope/bin/promptscope-1.0.0", link); err != nil {
		t.Fatal(err)
	}
	return home, current, link
}

var newBinary = []byte("#!/bin/sh\n")

func offer(tag string) staticTransport {
	sum := sha256.Sum256(newBinary)
	return staticTransport{
		latest:  releaseJSON(tag, "promptscope-"+tag+"-darwin-arm64", uint64(len(newBinary)), "sha256:"+hex.EncodeToString(sum[:]), false, false),
		payload: newBinary,
	}
}

func update(home, current, version string, transport ReleaseTransport, smoke func(string) (string, error), args ...string) (int, string) {
	var out, errOut strings.Builder
	err := Run(context.Background(), Options{
		Args: args, Version: version, Home: home, CurrentExe: current,
		PlatformSupported: boolPtr(true), Transport: transport, Smoke: smoke,
		Stdout: &out, Stderr: &errOut,
	})
	return ExitCode(err), out.String() + errOut.String()
}

func untouched(t *testing.T, current, link string) {
	t.Helper()
	body, err := os.ReadFile(link)
	if err != nil || string(body) != "old" {
		t.Fatalf("the command no longer runs the old binary: %q %v", body, err)
	}
	left, err := os.ReadDir(filepath.Dir(current))
	if err != nil {
		t.Fatal(err)
	}
	for _, entry := range left {
		if strings.HasSuffix(entry.Name(), ".partial") {
			t.Fatalf("left %s behind", entry.Name())
		}
	}
}

// The staged download must run and say it is the version the release names.
func TestABinaryThatFailsItsSmokeTestIsNotInstalled(t *testing.T) {
	cases := map[string]string{
		"crashes":       "#!/bin/sh\nexit 7\n",
		"other program": "#!/bin/sh\necho 'something 1.1.0'\n",
		"other version": "#!/bin/sh\necho 'promptscope 9.9.9'\n",
		"no version":    "#!/bin/sh\necho 'promptscope dev'\n",
		"not a binary":  "<html>not found</html>",
	}
	for name, script := range cases {
		t.Run(name, func(t *testing.T) {
			home, current, link := installed(t)
			sum := sha256.Sum256([]byte(script))
			transport := staticTransport{
				latest:  releaseJSON("v1.1.0", "promptscope-v1.1.0-darwin-arm64", uint64(len(script)), "sha256:"+hex.EncodeToString(sum[:]), false, false),
				payload: []byte(script),
			}
			code, said := update(home, current, "1.0.0", transport, nil)
			if code != 1 || !(strings.Contains(said, "smoke test") || strings.Contains(said, "could not run")) {
				t.Fatalf("exit %d: %s", code, said)
			}
			untouched(t, current, link)
		})
	}
}

func TestAWrongSizeIsRefused(t *testing.T) {
	home, current, link := installed(t)
	transport := offer("v1.1.0")
	transport.payload = append([]byte{}, "#!/bin/sh\nextra\n"...)
	code, said := update(home, current, "1.0.0", transport, nil)
	if code != 1 || !strings.Contains(said, "size mismatch") {
		t.Fatalf("exit %d: %s", code, said)
	}
	untouched(t, current, link)
}

type meanwhile struct {
	staticTransport
	during func()
}

func (m meanwhile) Download(ctx context.Context, url, dest string) error {
	m.during()
	return m.staticTransport.Download(ctx, url, dest)
}

// Somebody else replaced the command while the download ran: theirs wins.
func TestAnInstallThatChangedUnderTheUpdateIsLeftAlone(t *testing.T) {
	home, current, link := installed(t)
	theirs := filepath.Join(home, "theirs")
	if err := os.WriteFile(theirs, []byte("theirs"), 0o755); err != nil {
		t.Fatal(err)
	}
	swapped := false
	transport := meanwhile{offer("v1.1.0"), func() {
		if swapped {
			return
		}
		swapped = true
		tmp := link + ".new"
		if err := os.Symlink(theirs, tmp); err != nil {
			t.Fatal(err)
		}
		if err := os.Rename(tmp, link); err != nil {
			t.Fatal(err)
		}
	}}
	code, said := update(home, current, "1.0.0", transport, func(string) (string, error) { return "1.1.0", nil })
	if code != 1 || !strings.Contains(said, "install path changed") {
		t.Fatalf("exit %d: %s", code, said)
	}
	if target, _ := os.Readlink(link); target != theirs {
		t.Fatalf("link now %s", target)
	}
	if _, err := os.Stat(filepath.Join(filepath.Dir(current), "promptscope-1.1.0")); !os.IsNotExist(err) {
		t.Fatal("the rejected release stayed installed")
	}
}

// The last step fails: the old command keeps working and nothing is half done.
func TestAFailedLinkSwapKeepsTheOldVersion(t *testing.T) {
	for _, shape := range []string{"symlink", "plain file"} {
		t.Run(shape, func(t *testing.T) {
			home, current, link := installed(t)
			if shape == "plain file" {
				if err := os.Remove(link); err != nil {
					t.Fatal(err)
				}
				if err := os.WriteFile(link, []byte("old"), 0o755); err != nil {
					t.Fatal(err)
				}
				current = link
			}
			previous := renameFile
			t.Cleanup(func() { renameFile = previous })
			renameFile = func(from, to string) error {
				if to == link && strings.Contains(from, "-link-") {
					return errors.New("disk full")
				}
				return previous(from, to)
			}
			code, said := update(home, current, "1.0.0", offer("v1.1.0"), func(string) (string, error) { return "1.1.0", nil })
			if code != 1 || !strings.Contains(said, "disk full") {
				t.Fatalf("exit %d: %s", code, said)
			}
			body, err := os.ReadFile(link)
			if err != nil || string(body) != "old" {
				t.Fatalf("command: %q %v", body, err)
			}
			if _, err := os.Stat(filepath.Join(home, ".local", "share", "promptscope", "bin", "promptscope-1.1.0")); !os.IsNotExist(err) {
				t.Fatal("the release that was never linked stayed installed")
			}
		})
	}
}

func TestOnlyOneUpdateAtATime(t *testing.T) {
	home, current, link := installed(t)
	lock, err := acquireUpdateLock(filepath.Dir(current))
	if err != nil {
		t.Fatal(err)
	}
	defer lock.release()
	code, said := update(home, current, "1.0.0", offer("v1.1.0"), nil)
	if code != 1 || !strings.Contains(said, "already running") {
		t.Fatalf("exit %d: %s", code, said)
	}
	untouched(t, current, link)
}

// A plain-file install has no version in a link target to compare, so the
// running version alone must stop an older release, forced or not.
func TestForceNeverInstallsAnOlderRelease(t *testing.T) {
	home, _, link := installed(t)
	if err := os.Remove(link); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(link, []byte("old"), 0o755); err != nil {
		t.Fatal(err)
	}
	code, said := update(home, link, "1.2.0", offer("v1.1.0"), func(string) (string, error) { return "1.1.0", nil }, "--force")
	if code != 0 || !strings.Contains(said, "newer than the latest release") {
		t.Fatalf("exit %d: %s", code, said)
	}
	if body, err := os.ReadFile(link); err != nil || string(body) != "old" {
		t.Fatalf("command: %q %v", body, err)
	}
}
