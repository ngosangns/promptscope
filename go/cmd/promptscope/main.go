// Command promptscope is the self-updater for the installed promptscope CLI.
// Scan and report stay in the Rust binary this command replaces.
package main

import (
	"context"
	"fmt"
	"io"
	"os"

	"github.com/ngosangns/promptscope/go/internal/updater"
)

// version is stamped at build time: -ldflags "-X main.version=$(cat VERSION)".
// The repo-root VERSION file is the version promptscope update compares with
// GitHub release tags.
var version = "0.0.0-dev"

func main() {
	os.Exit(run(os.Args[1:], os.Stdout, os.Stderr))
}

func run(args []string, stdout, stderr io.Writer) int {
	if len(args) == 0 || args[0] == "--help" || args[0] == "-h" || args[0] == "help" {
		fmt.Fprintln(stdout, `promptscope — self-update for the installed CLI

usage: promptscope update [--check] [--json] [--force] [--replace-running-app]

update installs the latest stable GitHub release of the darwin-arm64 CLI.
Scan and report are the same binary after it is installed.`)
		return 0
	}
	if args[0] == "--version" || args[0] == "-V" || args[0] == "version" {
		fmt.Fprintf(stdout, "promptscope %s\n", version)
		return 0
	}
	if args[0] != "update" {
		fmt.Fprintf(stderr, "promptscope: unknown command %q (see: promptscope --help)\n", args[0])
		return 2
	}
	err := updater.Run(context.Background(), updater.Options{
		Args:    args[1:],
		Version: version,
		Stdout:  stdout,
		Stderr:  stderr,
	})
	if err != nil {
		return updater.ExitCode(err)
	}
	return 0
}
