package main

import (
	"bytes"
	"os"
	"os/exec"
	"strings"
	"testing"
)

func TestHelpAndVersionNeedNoUpdate(t *testing.T) {
	previous := version
	version = "1.2.3"
	t.Cleanup(func() { version = previous })

	for _, args := range [][]string{nil, {"--help"}, {"-h"}, {"help"}} {
		var out, errOut bytes.Buffer
		if code := run(args, &out, &errOut); code != 0 {
			t.Fatalf("%v: exit %d %s", args, code, errOut.String())
		}
		if !strings.Contains(out.String(), "promptscope update [--check] [--json] [--force] [--replace-running-app]") || errOut.Len() != 0 {
			t.Fatalf("%v: stdout %q stderr %q", args, out.String(), errOut.String())
		}
	}
	for _, args := range [][]string{{"--version"}, {"-V"}, {"version"}} {
		var out, errOut bytes.Buffer
		if code := run(args, &out, &errOut); code != 0 || out.String() != "promptscope 1.2.3\n" {
			t.Fatalf("%v: exit %d stdout %q", args, code, out.String())
		}
		if errOut.Len() != 0 {
			t.Fatalf("%v: stderr %q", args, errOut.String())
		}
	}
}

func TestUnknownCommandExitsTwo(t *testing.T) {
	var out, errOut bytes.Buffer
	if code := run([]string{"scan"}, &out, &errOut); code != 2 {
		t.Fatalf("exit %d", code)
	}
	if !strings.Contains(errOut.String(), `unknown command "scan"`) || out.Len() != 0 {
		t.Fatalf("stdout %q stderr %q", out.String(), errOut.String())
	}
}

func TestUpdatePassesExitCodeAndOutput(t *testing.T) {
	previous := version
	version = "1.0.0"
	t.Cleanup(func() { version = previous })
	t.Setenv("HOME", t.TempDir())

	var out, errOut bytes.Buffer
	if code := run([]string{"update", "--bogus"}, &out, &errOut); code != 2 {
		t.Fatalf("usage exit %d, stdout %q stderr %q", code, out.String(), errOut.String())
	}
	if !strings.Contains(errOut.String(), "unknown flag: --bogus") {
		t.Fatalf("stderr %q", errOut.String())
	}

	// A non-installed binary refuses before any network request.
	out.Reset()
	errOut.Reset()
	if code := run([]string{"update", "--json"}, &out, &errOut); code != 1 {
		t.Fatalf("refusal exit %d, stdout %q stderr %q", code, out.String(), errOut.String())
	}
	if !strings.Contains(out.String(), `"error"`) ||
		!(strings.Contains(out.String(), "only replaces") || strings.Contains(out.String(), "darwin-arm64 only")) {
		t.Fatalf("stdout %q", out.String())
	}
	if errOut.Len() != 0 {
		t.Fatalf("json mode wrote stderr %q", errOut.String())
	}
}

func TestMainProcessVersion(t *testing.T) {
	if os.Getenv("PROMPTSCOPE_RUN_MAIN") == "1" {
		os.Args = []string{"promptscope", "--version"}
		main()
		return
	}
	cmd := exec.Command(os.Args[0], "-test.run=TestMainProcessVersion")
	cmd.Env = append(os.Environ(), "PROMPTSCOPE_RUN_MAIN=1")
	output, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("child exited: %v\n%s", err, output)
	}
	if !strings.Contains(string(output), "promptscope 0.0.0-dev") {
		t.Fatalf("output %q", output)
	}
}
