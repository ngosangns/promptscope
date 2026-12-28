package updater

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func TestProductURLBuildersAndEmptyCompanion(t *testing.T) {
	p := product{name: "x", display: "X", repo: "o/r", companion: "x-upd"}
	if got := p.latestURL(); got != "https://api.github.com/repos/o/r/releases/latest" {
		t.Fatalf("latestURL %s", got)
	}
	if got := p.assetName("v1.0.0"); got != "x-v1.0.0-darwin-arm64" {
		t.Fatalf("assetName %s", got)
	}
	if got := p.companionAssetName("v1.0.0"); got != "x-upd-v1.0.0-darwin-arm64" {
		t.Fatalf("companion %s", got)
	}
	if got := p.downloadURL("v1.0.0", "a"); got != "https://github.com/o/r/releases/download/v1.0.0/a" {
		t.Fatalf("downloadURL %s", got)
	}
	p.companion = ""
	if got := p.companionAssetName("v1.0.0"); got != "" {
		t.Fatalf("empty companion %q", got)
	}
}

func TestGitHubTokenSources(t *testing.T) {
	t.Setenv("GITHUB_TOKEN", "")
	t.Setenv("GH_TOKEN", "")
	t.Setenv("PATH", "")
	if got := githubToken(); got != "" {
		t.Fatalf("missing gh returned %q", got)
	}
	t.Setenv("GH_TOKEN", "  from-gh-token  ")
	if got := githubToken(); got != "from-gh-token" {
		t.Fatalf("GH_TOKEN returned %q", got)
	}
	t.Setenv("GITHUB_TOKEN", "from-github-token")
	if got := githubToken(); got != "from-github-token" {
		t.Fatalf("GITHUB_TOKEN returned %q", got)
	}

	dir := t.TempDir()
	gh := filepath.Join(dir, "gh")
	if err := os.WriteFile(gh, []byte("#!/bin/sh\necho from-cli-token\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("GITHUB_TOKEN", "")
	t.Setenv("GH_TOKEN", "")
	t.Setenv("PATH", dir)
	if got := githubToken(); got != "from-cli-token" {
		t.Fatalf("gh auth returned %q", got)
	}
}

func TestFetchLatestBodyReadFailureAndSuccess(t *testing.T) {
	net := &fakeNet{answer: func(*http.Request) (*http.Response, error) { return reply(200, "", "ok"), nil }}
	if body, err := clientOver(net, "https://api.github.com/x").FetchLatest(context.Background()); err != nil || body != "ok" {
		t.Fatalf("body %q err %v", body, err)
	}
	net = &fakeNet{answer: func(*http.Request) (*http.Response, error) {
		response := reply(200, "", "")
		response.Body = io.NopCloser(failingReader{})
		return response, nil
	}}
	if _, err := clientOver(net, "https://api.github.com/x").FetchLatest(context.Background()); err == nil || !strings.Contains(err.Error(), "GitHub request failed:") {
		t.Fatalf("read error %v", err)
	}
}

func TestEnsureExecutableFailureOnMissingFile(t *testing.T) {
	err := ensureExecutable(filepath.Join(t.TempDir(), "missing"))
	if err == nil || !strings.Contains(err.Error(), "cannot chmod") {
		t.Fatalf("err %v", err)
	}
}

func TestFindWindowAssetShapes(t *testing.T) {
	good := windowDocument(strings.Repeat("a", 64))
	if asset, err := findWindowAsset(good, "2.0.0"); err != nil || asset == nil || asset.size != 3 {
		t.Fatalf("asset %+v err %v", asset, err)
	}
	if asset, err := findWindowAsset(`{"assets":[]}`, "2.0.0"); err != nil || asset != nil {
		t.Fatalf("missing app should be nil: %+v %v", asset, err)
	}
	cases := []string{
		`{`,
		strings.Replace(good, `"state":"uploaded"`, `"state":"starter"`, 1),
		strings.Replace(good, `"size":3`, `"size":0`, 1),
		strings.Replace(good, `sha256:`+strings.Repeat("a", 64), `md5:abcd`, 1),
		strings.Replace(good, "https://github.com/ngosangns/promptscope", "https://evil.example", 1),
	}
	for _, document := range cases {
		if _, err := findWindowAsset(document, "2.0.0"); err == nil {
			t.Fatalf("accepted %s", document)
		}
	}
}

type failingTransport struct {
	fetchErr    error
	downloadErr error
}

func (f failingTransport) FetchLatest(context.Context) (string, error) { return "", f.fetchErr }
func (f failingTransport) Download(context.Context, string, string) error {
	return f.downloadErr
}

func TestReplaceWindowRefusals(t *testing.T) {
	sum := sha256.Sum256([]byte("zip"))
	asset := &windowAsset{name: "app.zip", sha256: hex.EncodeToString(sum[:]), size: 3, url: "https://github.com/x/a"}
	running, unpack, verify := windowRunning, windowUnpack, windowVerify
	t.Cleanup(func() { windowRunning, windowUnpack, windowVerify = running, unpack, verify })
	windowRunning = func(string) bool { return false }
	windowVerify = func(string) error { return nil }
	base := func(t *testing.T) string {
		bundle := windowPath(t.TempDir())
		writeWindow(t, bundle, windowBundleID, "1.0.0")
		return bundle
	}

	bundle := base(t)
	if err := replaceWindow(context.Background(), failingTransport{downloadErr: errors.New("offline")}, bundle, asset, "2.0.0", false); err == nil || !strings.Contains(err.Error(), "offline") {
		t.Fatalf("download error %v", err)
	}
	windowUnpack = func(_, dir string) error {
		writeWindow(t, filepath.Join(dir, windowDisplay+".app"), windowBundleID, "1.5.0")
		return nil
	}
	if err := replaceWindow(context.Background(), windowFake{"zip"}, bundle, asset, "2.0.0", false); err == nil || !strings.Contains(err.Error(), "does not hold") {
		t.Fatalf("version mismatch error %v", err)
	}
	windowUnpack = func(_, dir string) error { return errors.New("ditto failed") }
	if err := replaceWindow(context.Background(), windowFake{"zip"}, bundle, asset, "2.0.0", false); err == nil || !strings.Contains(err.Error(), "cannot unpack") {
		t.Fatalf("unpack error %v", err)
	}
	windowUnpack = func(_, dir string) error {
		writeWindow(t, filepath.Join(dir, windowDisplay+".app"), windowBundleID, "2.0.0")
		return nil
	}
	windowVerify = func(string) error { return errors.New("bad signature") }
	if err := replaceWindow(context.Background(), windowFake{"zip"}, bundle, asset, "2.0.0", false); err == nil || !strings.Contains(err.Error(), "does not verify") {
		t.Fatalf("verify error %v", err)
	}
	windowVerify = func(string) error { return nil }
	calls := 0
	windowRunning = func(string) bool {
		calls++
		return calls > 1
	}
	if err := replaceWindow(context.Background(), windowFake{"zip"}, bundle, asset, "2.0.0", false); err == nil || !strings.Contains(err.Error(), "is running") {
		t.Fatalf("running after unpack error %v", err)
	}
	if runtime.GOOS == "darwin" {
		if err := replaceWindow(context.Background(), windowFake{"zip"}, bundle, asset, "2.0.0", true); err != nil {
			t.Fatalf("allowed running app: %v", err)
		}
	}
}

func TestStageVerifiedAndRotateHelpers(t *testing.T) {
	dir := t.TempDir()
	dest := filepath.Join(dir, "stage")
	// Download failure, size mismatch, and a missing smoke are reported.
	if message := stageVerified(context.Background(), failingTransport{downloadErr: &FetchError{Message: "no net"}}, nil, "u", dest, 3, "x", ""); message != "no net" {
		t.Fatalf("download message %q", message)
	}
	if message := stageVerified(context.Background(), failingTransport{downloadErr: &FetchError{Status: 503}}, nil, "u", dest, 3, "x", "1"); !strings.Contains(message, "download failed: HTTP 503") {
		t.Fatalf("download message %q", message)
	}
	payload := []byte("abc")
	sum := sha256.Sum256(payload)
	sha := hex.EncodeToString(sum[:])
	if message := stageVerified(context.Background(), windowFake{"abc"}, func(string) (string, error) { return "9.9.9", nil }, "u", dest, 3, sha, "1.0.0"); !strings.Contains(message, "smoke test printed") {
		t.Fatalf("smoke mismatch %q", message)
	}
	if message := stageVerified(context.Background(), windowFake{"abc"}, func(string) (string, error) { return "1.0.0", nil }, "u", dest, 3, sha, "1.0.0"); message != "" {
		t.Fatalf("good stage: %q", message)
	}
	if message := stageVerified(context.Background(), windowFake{"abc"}, func(string) (string, error) { return "1.0.0", nil }, "u", dest, 3, sha, ""); message != "" {
		t.Fatalf("companion stage without version: %q", message)
	}

	// undoRotation: with a kept backup it is moved back; without one it removes
	// the new file unless it is the same version.
	live := filepath.Join(dir, "live")
	previous := filepath.Join(dir, "live.previous")
	os.WriteFile(live, []byte("new"), 0o644)
	os.WriteFile(previous, []byte("old"), 0o644)
	undoRotation(live, &previous, false)
	if body, _ := os.ReadFile(live); string(body) != "old" {
		t.Fatalf("undo with backup: %q", body)
	}
	os.WriteFile(live, []byte("new"), 0o644)
	undoRotation(live, nil, false)
	if _, err := os.Stat(live); !os.IsNotExist(err) {
		t.Fatalf("undo without backup kept %v", err)
	}
	os.WriteFile(live, []byte("new"), 0o644)
	undoRotation(live, nil, true)
	if _, err := os.Stat(live); err != nil {
		t.Fatalf("same version undo removed %v", err)
	}
}

func TestParseUpdateArgsEdges(t *testing.T) {
	usage := "usage"
	if _, err := parseUpdateArgs([]string{"--force", "--force"}, usage); err == nil || !strings.Contains(err.Error(), "duplicate") {
		t.Fatalf("duplicate force %v", err)
	}
	if _, err := parseUpdateArgs([]string{"-x"}, usage); err == nil || !strings.Contains(err.Error(), "unknown flag") {
		t.Fatalf("unknown %v", err)
	}
	if _, err := parseUpdateArgs([]string{"extra"}, usage); err == nil || err.Error() != usage {
		t.Fatalf("positional %v", err)
	}
	flags, err := parseUpdateArgs([]string{"--force", "--check", "--replace-running-app"}, usage)
	if err != nil || !flags.force || !flags.check || flags.json || !flags.replaceRunning {
		t.Fatalf("flags %+v err %v", flags, err)
	}
	if _, err := parseUpdateArgs([]string{"--replace-running-app", "--replace-running-app"}, usage); err == nil || !strings.Contains(err.Error(), "duplicate") {
		t.Fatalf("duplicate replace-running-app %v", err)
	}
}

func TestExitErrorTextAndRunHelpWithDefaults(t *testing.T) {
	if got := (&ExitError{Code: 2}).Error(); !strings.Contains(got, "status 2") {
		t.Fatalf("error text %q", got)
	}
	if ExitCode(errors.New("other")) != 1 {
		t.Fatal("plain error should exit 1")
	}
}

func TestLayoutErrorPaths(t *testing.T) {
	if (&FetchError{Message: "m"}).Error() != "m" || (&FetchError{Status: 503}).Error() != "HTTP 503" {
		t.Fatal("FetchError text")
	}
	if !sameFileID(nil, nil) || sameFileID(nil, &fileIdentity{}) || sameFileID(&fileIdentity{}, nil) {
		t.Fatal("sameFileID nil handling")
	}
	id, err := fileID(filepath.Join(t.TempDir(), "missing"))
	if id != nil || err != nil {
		t.Fatalf("missing fileID %+v %v", id, err)
	}

	dir := t.TempDir()
	// uniqueAside falls back to a uuid when the pid-named file already exists.
	aside := filepath.Join(dir, fmt.Sprintf("%s-previous-%d", app.name, os.Getpid()))
	if err := os.WriteFile(aside, []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := uniqueAside(dir); got == aside || !strings.HasPrefix(got, aside+"-") {
		t.Fatalf("uniqueAside %s", got)
	}

	// rotateIntoPlace: a parent that is a regular file, and a destination that
	// is a directory, both fail before anything moves.
	blocker := filepath.Join(dir, "file")
	if err := os.WriteFile(blocker, []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	if _, err := rotateIntoPlace(filepath.Join(dir, "src"), filepath.Join(blocker, "dest")); err == nil || !strings.Contains(err.Error(), "cannot create") {
		t.Fatalf("rotate parent error %v", err)
	}
	destination := filepath.Join(dir, "destdir")
	if err := os.Mkdir(destination, 0o755); err != nil {
		t.Fatal(err)
	}
	if _, err := rotateIntoPlace(filepath.Join(dir, "src"), destination); err == nil || !strings.Contains(err.Error(), "cannot keep") {
		t.Fatalf("rotate dir error %v", err)
	}

	// publishLink refuses missing parents, non-file entries, and a failed
	// symlink placement; placeSymlink removes its temp name on failure.
	l := layout{link: filepath.Join(blocker, "bin", "promptscope"), dir: filepath.Join(dir, "bin")}
	if _, err := publishLink(l, filepath.Join(l.dir, "promptscope-1.0.0")); err == nil || !strings.Contains(err.Error(), "cannot create") {
		t.Fatalf("publish parent error %v", err)
	}
	l2 := layout{link: filepath.Join(dir, "linkdir"), dir: filepath.Join(dir, "bin2")}
	if err := os.Mkdir(l2.link, 0o755); err != nil {
		t.Fatal(err)
	}
	if _, err := publishLink(l2, filepath.Join(l2.dir, "promptscope-1.0.0")); err == nil || !strings.Contains(err.Error(), "not a file or a symlink") {
		t.Fatalf("publish dir error %v", err)
	}
	if err := placeSymlink(l2.link, "target"); err == nil || !strings.Contains(err.Error(), "cannot replace") {
		t.Fatalf("placeSymlink over dir %v", err)
	}
	entries, _ := os.ReadDir(dir)
	for _, entry := range entries {
		if strings.Contains(entry.Name(), "-link-") {
			t.Fatalf("placeSymlink left %s", entry.Name())
		}
	}

	// A lock path that is a directory cannot be opened.
	lockDir := filepath.Join(dir, "lockdir")
	if err := os.MkdirAll(filepath.Join(lockDir, ".update.lock"), 0o755); err != nil {
		t.Fatal(err)
	}
	if _, err := acquireUpdateLock(lockDir); err == nil || !strings.Contains(err.Error(), "cannot open") {
		t.Fatalf("lock dir error %v", err)
	}
	// And a regular file where the directory should be fails MkdirAll.
	if _, err := acquireUpdateLock(blocker); err == nil || !strings.Contains(err.Error(), "cannot create") {
		t.Fatalf("lock file error %v", err)
	}

	// verifyFile handles missing files and directories (read error).
	if err := verifyFile(filepath.Join(dir, "missing"), 1, "x"); err == nil || !strings.Contains(err.Error(), "cannot read") {
		t.Fatalf("verify missing %v", err)
	}
	if err := verifyFile(dir, 1, "x"); err == nil {
		t.Fatal("verify accepted a directory")
	}

	// restoreLink on a missing backup cleans up whatever took the link's place.
	gone := filepath.Join(dir, "gone-link")
	os.WriteFile(gone, []byte("x"), 0o644)
	if err := restoreLink(gone, linkBackup{kind: linkBackupMissing}); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Lstat(gone); !os.IsNotExist(err) {
		t.Fatalf("restore missing kept the file: %v", err)
	}
	if err := restoreLink(gone, linkBackup{kind: linkBackupMissing}); err != nil {
		t.Fatal(err)
	}
}
