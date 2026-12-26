package updater

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestJSONReportIsOneValidObject(t *testing.T) {
	home, current, _ := installed(t)
	var out, errOut strings.Builder
	err := Run(context.Background(), Options{
		Args:              []string{"--check", "--json"},
		Version:           "1.0.0",
		Home:              home,
		CurrentExe:        current,
		PlatformSupported: boolPtr(true),
		Transport:         offer("v1.1.0"),
		Stdout:            &out,
		Stderr:            &errOut,
	})
	if err != nil {
		t.Fatal(err, errOut.String())
	}
	if errOut.Len() != 0 {
		t.Fatalf("stderr in json mode: %q", errOut.String())
	}
	var report map[string]any
	if err := json.Unmarshal([]byte(out.String()), &report); err != nil {
		t.Fatalf("not JSON: %q (%v)", out.String(), err)
	}
	if report["current"] != "1.0.0" || report["latest"] != "1.1.0" || report["updateAvailable"] != true {
		t.Fatalf("report %v", report)
	}
	if report["asset"] != "promptscope-v1.1.0-darwin-arm64" {
		t.Fatalf("asset %v", report["asset"])
	}
	if _, hasError := report["error"]; hasError {
		t.Fatalf("unexpected error field: %v", report)
	}
	if strings.TrimSuffix(out.String(), "\n") != strings.TrimSpace(out.String()) || strings.Count(out.String(), "\n") != 1 {
		t.Fatalf("json report spans lines: %q", out.String())
	}

	// A failing run still prints one JSON object with its error, not stderr text.
	out.Reset()
	err = Run(context.Background(), Options{
		Args:              []string{"--json", "--bogus"},
		Version:           "1.0.0",
		Home:              home,
		CurrentExe:        current,
		PlatformSupported: boolPtr(true),
		Transport:         offer("v1.1.0"),
		Stdout:            &out,
		Stderr:            &errOut,
	})
	_ = err
	if out.Len() != 0 || !strings.Contains(errOut.String(), "unknown flag") {
		t.Fatalf("usage error stdout %q stderr %q", out.String(), errOut.String())
	}

	errOut.Reset()
	out.Reset()
	err = Run(context.Background(), Options{
		Args:              []string{"--json"},
		Version:           "not-a-version",
		Home:              home,
		CurrentExe:        current,
		PlatformSupported: boolPtr(true),
		Transport:         offer("v1.1.0"),
		Stdout:            &out,
		Stderr:            &errOut,
	})
	if ExitCode(err) != 1 || err.Error() == "" {
		t.Fatalf("err %v exit %d", err, ExitCode(err))
	}
	var failed map[string]any
	if jsonErr := json.Unmarshal([]byte(out.String()), &failed); jsonErr != nil {
		t.Fatalf("failed report not JSON: %q (%v)", out.String(), jsonErr)
	}
	if !strings.Contains(failed["error"].(string), "not X.Y.Z") {
		t.Fatalf("error field %v", failed["error"])
	}
	if errOut.Len() != 0 {
		t.Fatalf("stderr in json mode: %q", errOut.String())
	}
}

func TestJSONReportIncludesWindowApp(t *testing.T) {
	home := t.TempDir()
	bundle := windowPath(home)
	writeWindow(t, bundle, windowBundleID, "1.0.0")
	latest := "2.0.0"
	r := report{current: "1.0.0", latest: &latest, installPath: "/x", app: &windowReport{Path: bundle, Installed: "1.0.0"}}
	text := jsonReport(r)
	if !strings.Contains(text, `"app":{"path":`) || !strings.Contains(text, `"updated":false`) {
		t.Fatalf("report %s", text)
	}
}

func TestRunWithoutHomeOrInstalledBinary(t *testing.T) {
	t.Setenv("HOME", "")
	var out, errOut strings.Builder
	err := Run(context.Background(), Options{
		Version:           "1.0.0",
		CurrentExe:        filepath.Join(t.TempDir(), "promptscope-1.0.0"),
		PlatformSupported: boolPtr(true),
		Transport:         offer("v1.1.0"),
		Stdout:            &out,
		Stderr:            &errOut,
	})
	if ExitCode(err) != 1 || !strings.Contains(errOut.String(), "HOME is not set") {
		t.Fatalf("err %v stderr %q", err, errOut.String())
	}
}

func TestSmokeBinaryReadsVersionLine(t *testing.T) {
	dir := t.TempDir()
	script := func(body string) string {
		path := filepath.Join(dir, "probe")
		if err := os.WriteFile(path, []byte("#!/bin/sh\n"+body), 0o755); err != nil {
			t.Fatal(err)
		}
		return path
	}
	if got, err := smokeBinary(script("printf 'promptscope 1.2.3\\nextra\\n'\n")); err != nil || got != "1.2.3" {
		t.Fatalf("got %q err %v", got, err)
	}
	if _, err := smokeBinary(script("exit 3\n")); err == nil || !strings.Contains(err.Error(), "exit 3") {
		t.Fatalf("exit error %v", err)
	}
	if _, err := smokeBinary(script("printf 'other 1.2.3\\n'\n")); err == nil || !strings.Contains(err.Error(), "printed") {
		t.Fatalf("prefix error %v", err)
	}
	if _, err := smokeBinary(script("printf 'promptscope dev\\n'\n")); err == nil || !strings.Contains(err.Error(), "printed") {
		t.Fatalf("version error %v", err)
	}
	if _, err := smokeBinary(filepath.Join(dir, "missing")); err == nil {
		t.Fatal("missing binary passed")
	}
}

func TestParseReleaseRejectsBadShapes(t *testing.T) {
	cases := map[string]string{
		"not json":        `{`,
		"not an object":   `[]`,
		"draft type":      `{"tag_name":"v1.2.3","draft":"no"}`,
		"missing assets":  `{"tag_name":"v1.2.3","draft":false,"prerelease":false}`,
		"asset not map":   `{"tag_name":"v1.2.3","draft":false,"prerelease":false,"assets":["x"]}`,
		"empty size":      strings.Replace(releaseJSON("v1.2.3", "promptscope-v1.2.3-darwin-arm64", 1, "sha256:"+strings.Repeat("a", 64), false, false), `"size": 1`, `"size": 0`, 1),
		"bad size":        strings.Replace(releaseJSON("v1.2.3", "promptscope-v1.2.3-darwin-arm64", 1, "sha256:"+strings.Repeat("a", 64), false, false), `"size": 1`, `"size": "1"`, 1),
		"bad state":       strings.Replace(releaseJSON("v1.2.3", "promptscope-v1.2.3-darwin-arm64", 1, "sha256:"+strings.Repeat("a", 64), false, false), `"state": "uploaded"`, `"state": "starter"`, 1),
		"duplicate asset": releaseJSON("v1.2.3", "promptscope-v1.2.3-darwin-arm64", 1, "sha256:"+strings.Repeat("a", 64), false, false),
		"missing companion": `{"tag_name":"v1.2.3","draft":false,"prerelease":false,"assets":[` +
			assetObject("v1.2.3", "promptscope-v1.2.3-darwin-arm64", 1, "sha256:"+strings.Repeat("a", 64)) + `]}`,
	}
	// Make the duplicate case really contain the primary twice.
	asset := assetObject("v1.2.3", "promptscope-v1.2.3-darwin-arm64", 1, "sha256:"+strings.Repeat("a", 64))
	cases["duplicate asset"] = `{"tag_name":"v1.2.3","draft":false,"prerelease":false,"assets":[` + asset + `,` + asset + `]}`
	for name, document := range cases {
		t.Run(name, func(t *testing.T) {
			if _, err := parseRelease(document); err == nil {
				t.Fatalf("accepted %s", document)
			}
		})
	}
}

func TestDigestAndVersionParsing(t *testing.T) {
	const hex = "0123456789abcdef0123456789ABCDEF0123456789abcdef0123456789abcdef"
	if got, ok := parseDigest("sha256:" + hex); !ok || got != strings.ToLower(hex) {
		t.Fatalf("digest %q %v", got, ok)
	}
	for _, bad := range []string{"", "sha512:" + hex, "sha256:" + hex[:63], "sha256:" + hex[:63] + "g"} {
		if _, ok := parseDigest(bad); ok {
			t.Errorf("accepted digest %q", bad)
		}
	}
	for _, bad := range []string{"1.2", "01.2.3", "1.2.3-rc1", "v1.2.3", "1.2.3.4"} {
		if _, ok := parseSemver(bad); ok {
			t.Errorf("accepted version %q", bad)
		}
	}
	if _, ok := asU64(json.Number("x")); ok {
		t.Error("asU64 accepted x")
	}
	if _, ok := asU64(json.Number("12")); !ok {
		t.Error("asU64 refused 12")
	}
	if _, ok := asU64(12.0); ok {
		t.Error("asU64 accepted a float")
	}
	if marshalJSON("<tag>") != `"<tag>"` {
		t.Errorf("marshalJSON escaped HTML: %s", marshalJSON("<tag>"))
	}
}
